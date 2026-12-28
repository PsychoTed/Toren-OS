// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::secure_places::{Places, Slot};
use crate::{input::Update, placement::Point, rect::Rect};
use libtoren::PowerAction;

/// What the secure attention view offers. None of it goes through an app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrustedAction {
    Power(PowerAction),
    /// Back to the built-in look (ADR-0043), then to the desktop.
    ResetAppearance,
    /// Leave the view: the desktop as it was.
    Back,
    /// Yes to Files, which asks to change system files, with the password typed (ADR-0064).
    Unlock,
}

pub struct Button {
    pub slot: Slot,
    /// Message ID (`i18n/`): system text, never from a theme.
    pub label: &'static str,
    pub action: TrustedAction,
    scancode: u16,
}

const fn button(slot: Slot, label: &'static str, action: TrustedAction, scancode: u16) -> Button {
    Button {
        slot,
        label,
        action,
        scancode,
    }
}

const OFF: TrustedAction = TrustedAction::Power(PowerAction::PowerOff);
const RESTART: TrustedAction = TrustedAction::Power(PowerAction::Restart);
const RESET: TrustedAction = TrustedAction::ResetAppearance;
const BUTTONS: [Button; 5] = [
    button(Slot(0, false), "trusted-back", TrustedAction::Back, 0x01), // Esc
    button(
        Slot(0, true),
        "trusted-unlock-yes",
        TrustedAction::Unlock,
        0x1c,
    ), // Enter
    button(Slot(1, false), "menu-power-off", OFF, 0x19),               // P
    button(Slot(1, true), "menu-power-restart", RESTART, 0x13),        // R
    button(Slot(2, false), "trusted-reset-appearance", RESET, 0x14),   // T
];

/// The buttons to show, with their numbers. Without a desktop behind the view there is only power.
fn numbered(desktop: bool, unlock: bool) -> impl Iterator<Item = (usize, &'static Button)> {
    BUTTONS
        .iter()
        .enumerate()
        .filter(move |(_, button)| match button.action {
            TrustedAction::Power(_) => true,
            TrustedAction::ResetAppearance | TrustedAction::Back => desktop,
            TrustedAction::Unlock => desktop && unlock,
        })
}

pub fn buttons(desktop: bool, unlock: bool) -> impl Iterator<Item = &'static Button> {
    numbered(desktop, unlock).map(|(_, button)| button)
}

pub struct Controls {
    cursor: Point,
    moved: bool,
    pressed: Option<TrustedAction>,
    down: bool,
    keys: [bool; BUTTONS.len()],
    desktop: bool,
    /// Whether Files asks for an unlock.
    pub unlock: bool,
    /// Whether letters are a password, and no shortcuts.
    pub typing: bool,
}

impl Controls {
    pub fn new(desktop: bool) -> Self {
        Self {
            cursor: Point(0, 8),
            moved: false,
            pressed: None,
            down: false,
            keys: [false; BUTTONS.len()],
            desktop,
            unlock: false,
            typing: false,
        }
    }

    pub fn cursor(&self) -> Option<Point> {
        self.moved.then_some(self.cursor)
    }

    pub fn input(&mut self, event: Update, width: u32, height: u32) -> Option<TrustedAction> {
        match event {
            Update::PointerMove { axis, delta } => {
                let Point(x, y) = self.cursor;
                self.cursor = if axis == 0 {
                    Point(x.saturating_add_signed(delta).min(width - 1), y)
                } else {
                    Point(x, y.saturating_add_signed(delta).clamp(8, height - 1))
                };
                self.moved = true;
                None
            }
            Update::PointerButton { pressed } => {
                if core::mem::replace(&mut self.down, pressed) == pressed {
                    return None;
                }
                let Point(x, y) = self.cursor;
                let places = Places::new(width, height, self.desktop);
                let current = buttons(self.desktop, self.unlock)
                    .find(|button| {
                        places
                            .button(button.slot)
                            .intersect(Rect(x, y, 1, 1))
                            .is_some()
                    })
                    .map(|button| button.action);
                if pressed {
                    self.pressed = current;
                    None
                } else {
                    self.pressed
                        .take()
                        .filter(|&action| Some(action) == current)
                }
            }
            Update::KeyChanged(key) => {
                let (index, button) = numbered(self.desktop, self.unlock)
                    .find(|(_, button)| button.scancode == key.scancode)?;
                if self.typing
                    && !matches!(button.action, TrustedAction::Back | TrustedAction::Unlock)
                {
                    self.keys[index] = false;
                    return None;
                }
                let was_down = core::mem::replace(&mut self.keys[index], key.pressed);
                (was_down && !key.pressed).then_some(button.action)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sak::KeyEvent;

    #[test]
    fn preexisting_releases_and_cross_button_drags_do_not_activate() {
        let mut view = Controls::new(true);
        let mut input = |event| view.input(event, 640, 480);
        let button = |pressed| Update::PointerButton { pressed };
        let key = |pressed| {
            Update::KeyChanged(KeyEvent {
                scancode: 0x19,
                pressed,
            })
        };
        let places = Places::new(640, 480, true);
        let Rect(x, y, ..) = places.button(Slot(1, false));
        let across = places.button(Slot(1, true)).0 - x;
        let right = |delta: u32| Update::PointerMove {
            axis: 0,
            delta: delta as i32,
        };
        input(right(x));
        input(Update::PointerMove {
            axis: 1,
            delta: y as i32 - 8,
        });
        assert_eq!(input(button(false)), None);
        assert_eq!(input(key(false)), None);
        assert_eq!(input(button(true)), None);
        input(right(across));
        assert_eq!(input(button(false)), None);
        assert_eq!(input(button(true)), None);
        assert_eq!(
            input(button(false)),
            Some(TrustedAction::Power(PowerAction::Restart))
        );
        assert_eq!(input(key(true)), None);
        assert_eq!(
            input(key(false)),
            Some(TrustedAction::Power(PowerAction::PowerOff))
        );
        assert_eq!(view.cursor(), Some(Point(x + across, y)));
    }

    #[test]
    fn the_way_back_needs_a_desktop_and_a_fresh_key() {
        let press_and_release = |desktop, scancode| {
            let mut view = Controls::new(desktop);
            [false, true, false].map(|pressed| {
                view.input(Update::KeyChanged(KeyEvent { scancode, pressed }), 640, 480)
            })
        };
        assert_eq!(
            press_and_release(true, 0x01),
            [None, None, Some(TrustedAction::Back)]
        );
        assert_eq!(
            press_and_release(true, 0x14),
            [None, None, Some(TrustedAction::ResetAppearance)]
        );
        for scancode in [0x01, 0x14] {
            assert_eq!(press_and_release(false, scancode), [None; 3]);
        }
    }

    #[test]
    fn a_password_turns_nothing_off_and_only_a_question_can_be_answered() {
        let mut view = Controls::new(true);
        let key = |view: &mut Controls, scancode, pressed| {
            view.input(Update::KeyChanged(KeyEvent { scancode, pressed }), 640, 480)
        };
        key(&mut view, 0x19, true);
        view.typing = true;
        for scancode in [0x19, 0x13, 0x14, 0x1c] {
            for pressed in [false, true, false, true] {
                assert_eq!(key(&mut view, scancode, pressed), None);
            }
        }
        // P went down as a letter: letting go of it is no shortcut either.
        view.typing = false;
        assert_eq!(key(&mut view, 0x19, false), None);
        view.typing = true;
        view.unlock = true;
        for (scancode, action) in [(0x1c, TrustedAction::Unlock), (0x01, TrustedAction::Back)] {
            assert_eq!(key(&mut view, scancode, true), None);
            assert_eq!(key(&mut view, scancode, false), Some(action));
        }
    }

    #[test]
    fn every_label_fits_its_button_and_each_has_its_own_place() {
        let Rect(_, _, width, _) = Places::new(480, 320, true).button(Slot(0, false));
        for (index, button) in BUTTONS.iter().enumerate() {
            for text in crate::i18n::all(button.label) {
                assert_ne!(text, button.label);
                let needs = crate::vector::width(text, crate::vector::TITLE);
                assert!(needs <= width - 16, "{text}");
            }
            assert!(
                BUTTONS[..index]
                    .iter()
                    .all(|other| other.slot != button.slot)
            );
        }
    }
}

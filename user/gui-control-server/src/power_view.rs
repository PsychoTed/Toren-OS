// SPDX-License-Identifier: MIT OR Apache-2.0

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
}

pub struct Button {
    pub rect: Rect,
    /// Message ID (`i18n/`): system text, never from a theme.
    pub label: &'static str,
    pub action: TrustedAction,
    scancode: u16,
}

const WIDTH: u32 = 192;
const fn button(
    column: u32,
    row: u32,
    label: &'static str,
    action: TrustedAction,
    scancode: u16,
) -> Button {
    Button {
        rect: Rect(16 + column * (WIDTH + 8), 24 + row * 32, WIDTH, 24),
        label,
        action,
        scancode,
    }
}

const BUTTONS: [Button; 4] = [
    button(
        0,
        0,
        "menu-power-off",
        TrustedAction::Power(PowerAction::PowerOff),
        0x19,
    ), // P
    button(
        1,
        0,
        "menu-power-restart",
        TrustedAction::Power(PowerAction::Restart),
        0x13,
    ), // R
    button(
        0,
        1,
        "trusted-reset-appearance",
        TrustedAction::ResetAppearance,
        0x14,
    ), // T
    button(1, 1, "trusted-back", TrustedAction::Back, 0x01), // Esc
];

/// The buttons to show: without a desktop behind the view there is only power.
pub fn buttons(desktop: bool) -> &'static [Button] {
    if desktop { &BUTTONS } else { &BUTTONS[..2] }
}

pub struct Controls {
    cursor: Point,
    moved: bool,
    pressed: Option<TrustedAction>,
    down: bool,
    keys: [bool; BUTTONS.len()],
    desktop: bool,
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
                let current = buttons(self.desktop)
                    .iter()
                    .find(|button| button.rect.intersect(Rect(x, y, 1, 1)).is_some())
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
                let index = buttons(self.desktop)
                    .iter()
                    .position(|button| button.scancode == key.scancode)?;
                let was_down = core::mem::replace(&mut self.keys[index], key.pressed);
                (was_down && !key.pressed).then_some(BUTTONS[index].action)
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
        input(Update::PointerMove { axis: 0, delta: 18 });
        input(Update::PointerMove { axis: 1, delta: 20 });
        assert_eq!(input(button(false)), None);
        assert_eq!(input(key(false)), None);
        assert_eq!(input(button(true)), None);
        input(Update::PointerMove {
            axis: 0,
            delta: 205,
        });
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
        assert_eq!(view.cursor(), Some(Point(223, 28)));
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
    fn every_label_fits_its_button_and_no_buttons_overlap() {
        for (index, button) in BUTTONS.iter().enumerate() {
            for text in crate::i18n::all(button.label) {
                assert_ne!(text, button.label);
                assert!(text.chars().count() as u32 * 8 <= WIDTH - 8, "{text}");
            }
            for other in &BUTTONS[..index] {
                assert!(button.rect.intersect(other.rect).is_none());
            }
        }
    }
}

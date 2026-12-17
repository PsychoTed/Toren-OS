// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    placement::{Point, TASK},
    rect::Rect,
    sak::KeyEvent,
};

use libtoren::PowerAction;

const LEFT_SUPER: u16 = 0x15b;
const RIGHT_SUPER: u16 = 0x15c;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;
const WIDTH: u32 = 112;
const ROW_HEIGHT: u32 = 24;
const PANEL_GAP: u32 = 4;
pub const APPS: [(&str, u32); 1] = [("Terminal", 0)];

/// One activation from a keyboard launch in the Apps menu. It may only focus
/// the launched terminal's first frame (ADR-0019 activation token), never a
/// frame from another client that happens to present first (GUI-074).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchFocus {
    pending: bool,
}

impl LaunchFocus {
    /// Slot that the launcher worker connects its terminal to.
    pub const SLOT: usize = 0;

    pub fn arm(&mut self, keyboard: bool) {
        self.pending = keyboard;
    }

    pub fn cancel(&mut self) {
        self.pending = false;
    }

    /// Consume the token only for the launched terminal's first frame; frames
    /// from any other slot leave it untouched. The token is armed only while
    /// the launcher slot is empty and cancelled when that slot closes, so the
    /// first slot-0 frame after arming belongs to the launched terminal. The
    /// terminal may set its title, which already opens its window, before
    /// that frame, so "window is new" is not the right test here.
    pub fn take(&mut self, slot: usize) -> bool {
        if self.pending && slot == Self::SLOT {
            self.pending = false;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Button,
    Row(usize),
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Launch { index: u32, keyboard: bool },
    Power(PowerAction),
}

#[derive(Default)]
pub struct Menu {
    pub visible: bool,
    pub confirm: Option<PowerAction>,
    power: bool,
    held_super: u8,
    super_alone: bool,
    captured_keys: [u64; 8],
    forwarded_keys: [u64; 8],
    pressed: Option<Target>,
}

impl Menu {
    pub fn new(power: bool) -> Self {
        Self {
            power,
            ..Self::default()
        }
    }

    pub fn button_rect(panel_y: u32) -> Rect {
        Rect(TASK, panel_y, TASK - 1, ROW_HEIGHT)
    }

    pub fn menu_rect(&self, panel_y: u32) -> Rect {
        let bottom = panel_y.saturating_sub(PANEL_GAP);
        let height = (ROW_HEIGHT * self.labels().len() as u32).min(bottom);
        Rect(TASK, bottom - height, WIDTH, height)
    }

    pub fn labels(&self) -> &[&'static str] {
        match self.confirm {
            Some(PowerAction::PowerOff) => &["Power off?", "Cancel", "Confirm"],
            Some(PowerAction::Restart) => &["Restart?", "Cancel", "Confirm"],
            None if self.power => &["Power off (P)", "Restart (R)", APPS[0].0],
            None => &[APPS[0].0],
        }
    }

    fn close(&mut self) {
        self.visible = false;
        self.confirm = None;
        self.pressed = None;
    }

    fn choose(&mut self, row: usize, keyboard: bool) -> Option<MenuAction> {
        if let Some(action) = self.confirm {
            if row == 0 {
                return None;
            }
            self.close();
            return (row == 2).then_some(MenuAction::Power(action));
        }
        if self.power && row < 2 {
            self.confirm = Some([PowerAction::PowerOff, PowerAction::Restart][row]);
            return None;
        }
        self.close();
        Some(MenuAction::Launch {
            index: APPS[0].1,
            keyboard,
        })
    }

    pub fn key(&mut self, event: KeyEvent) -> (bool, Option<MenuAction>) {
        let super_bit = match event.scancode {
            LEFT_SUPER => 1,
            RIGHT_SUPER => 2,
            _ => 0,
        };
        if super_bit != 0 {
            if event.pressed && self.held_super & super_bit == 0 {
                self.super_alone = self.held_super == 0 && self.forwarded_keys == [0; 8];
                self.held_super |= super_bit;
            } else if !event.pressed && self.held_super & super_bit != 0 {
                self.held_super &= !super_bit;
                if self.held_super == 0 && self.super_alone {
                    if self.visible {
                        self.close();
                    } else {
                        self.visible = true;
                    }
                }
            }
            return (true, None);
        }
        let index = usize::from(event.scancode);
        let Some(word) = self.captured_keys.get_mut(index / 64) else {
            return (self.visible, None);
        };
        let bit = 1u64 << (index % 64);
        let forwarded = &mut self.forwarded_keys[index / 64];
        if !event.pressed {
            *forwarded &= !bit;
            let captured = *word & bit != 0;
            *word &= !bit;
            return (captured, None);
        }
        self.super_alone = false;
        if *word & bit != 0 {
            return (true, None);
        }
        if self.held_super != 0 {
            if *forwarded & bit == 0 {
                *word |= bit;
            }
            return (true, None);
        }
        if !self.visible {
            *forwarded |= bit;
            return (false, None);
        }
        if *forwarded & bit != 0 {
            return (true, None);
        }
        *word |= bit;
        let action = match event.scancode {
            ESCAPE => {
                self.close();
                None
            }
            ENTER if self.confirm.is_some() => self.choose(2, true),
            ENTER => self.choose(self.labels().len() - 1, true),
            0x19 if self.power && self.confirm.is_none() => self.choose(0, true), // P
            0x13 if self.power && self.confirm.is_none() => self.choose(1, true), // R
            _ => None,
        };
        (true, action)
    }

    pub fn pointer(
        &mut self,
        cursor: Point,
        panel_y: u32,
        down: bool,
    ) -> (bool, Option<MenuAction>) {
        let point = Rect(cursor.0, cursor.1, 1, 1);
        let target = if Self::button_rect(panel_y).intersect(point).is_some() {
            Target::Button
        } else if self.visible && self.menu_rect(panel_y).intersect(point).is_some() {
            let top = self.menu_rect(panel_y).1;
            Target::Row(((cursor.1 - top) / ROW_HEIGHT) as usize)
        } else {
            Target::Outside
        };
        if down {
            if self.pressed.is_some() {
                return (true, None);
            }
            if self.visible || target == Target::Button {
                self.pressed = Some(target);
                return (true, None);
            }
        } else if let Some(pressed) = self.pressed.take() {
            if pressed == target {
                match target {
                    Target::Button if !self.visible => self.visible = true,
                    Target::Button | Target::Outside => self.close(),
                    Target::Row(index) => return (true, self.choose(index, false)),
                }
            }
            return (true, None);
        }
        (false, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_focus_only_goes_to_the_launched_windows_first_frame() {
        let mut focus = LaunchFocus::default();
        assert!(!focus.take(LaunchFocus::SLOT));
        focus.arm(true);
        // Another client presenting first gets nothing and leaves the token.
        for slot in 1..8 {
            assert!(!focus.take(slot));
        }
        assert!(focus.take(LaunchFocus::SLOT));
        assert!(!focus.take(LaunchFocus::SLOT));
        focus.arm(false);
        assert!(!focus.take(LaunchFocus::SLOT));
        focus.arm(true);
        focus.cancel();
        assert!(!focus.take(LaunchFocus::SLOT));
    }

    #[test]
    fn double_click_on_either_power_action_cannot_confirm_it() {
        let panel = 200;
        for row in [0, 1] {
            let mut menu = Menu::new(true);
            menu.visible = true;
            let Rect(x, y, _, _) = menu.menu_rect(panel);
            let point = Point(x + 2, y + row * ROW_HEIGHT + 2);
            for down in [true, false, true, false] {
                assert_eq!(menu.pointer(point, panel, down), (true, None));
            }
        }
        let mut menu = Menu::new(true);
        menu.visible = true;
        let Rect(x, y, _, _) = menu.menu_rect(panel);
        let restart = Point(x + 2, y + ROW_HEIGHT + 2);
        let confirm = Point(x + 2, y + 2 * ROW_HEIGHT + 2);
        menu.pointer(restart, panel, true);
        assert_eq!(menu.pointer(restart, panel, false), (true, None));
        menu.pointer(confirm, panel, true);
        assert_eq!(
            menu.pointer(confirm, panel, false),
            (true, Some(MenuAction::Power(PowerAction::Restart)))
        );
    }

    #[test]
    fn power_needs_a_separate_confirmation_and_repeats_are_ignored() {
        let mut menu = Menu::new(true);
        menu.visible = true;
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        assert_eq!(menu.key(key(0x19, true)), (true, None));
        assert_eq!(menu.confirm, Some(PowerAction::PowerOff));
        assert_eq!(menu.key(key(0x19, true)), (true, None));
        assert_eq!(menu.key(key(0x19, false)), (true, None));
        assert_eq!(menu.key(key(ESCAPE, true)), (true, None));
        assert!(!menu.visible);
        menu.visible = true;
        assert_eq!(menu.key(key(0x13, true)), (true, None));
        assert_eq!(
            menu.key(key(ENTER, true)),
            (true, Some(MenuAction::Power(PowerAction::Restart)))
        );
        assert_eq!(menu.key(key(ENTER, true)), (true, None));
    }

    #[test]
    fn super_combo_is_consumed_even_when_super_is_released_first() {
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::default();
        const L: u16 = 0x26;
        assert_eq!(menu.key(key(L, true)), (false, None));
        menu.key(key(LEFT_SUPER, true));
        assert_eq!(menu.key(key(L, true)), (true, None));
        // A release belonging to a prior client press must still pass.
        assert_eq!(menu.key(key(L, false)), (false, None));
        assert_eq!(menu.key(key(L, true)), (true, None));
        menu.key(key(LEFT_SUPER, false));
        assert_eq!(menu.key(key(L, true)), (true, None));
        assert_eq!(menu.key(key(L, false)), (true, None));
        assert_eq!(menu.key(key(L, true)), (false, None));
        assert!(!menu.visible);
    }

    #[test]
    fn menu_leaves_a_gap_before_the_apps_button() {
        let Rect(_, top, _, height) = Menu::default().menu_rect(200);
        assert_eq!(height, ROW_HEIGHT);
        assert_eq!(top + height, 196);
        assert!(
            Menu::default()
                .menu_rect(200)
                .intersect(Menu::button_rect(200))
                .is_none()
        );
    }

    #[test]
    fn menu_rect_is_clipped_to_the_space_above_a_short_panel() {
        assert_eq!(Menu::default().menu_rect(5), Rect(TASK, 0, WIDTH, 1));
        assert_eq!(Menu::default().menu_rect(2), Rect(TASK, 0, WIDTH, 0));
    }

    #[test]
    fn only_a_bare_super_tap_toggles_and_activation_consumes_repeat_and_release() {
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::default();
        for event in [
            key(LEFT_SUPER, true),
            key(ESCAPE, true),
            key(LEFT_SUPER, false),
        ] {
            menu.key(event);
        }
        assert!(!menu.visible);
        menu.key(key(RIGHT_SUPER, true));
        menu.key(key(RIGHT_SUPER, true));
        menu.key(key(RIGHT_SUPER, false));
        assert!(menu.visible);
        assert_eq!(
            menu.key(key(ENTER, true)),
            (
                true,
                Some(MenuAction::Launch {
                    index: 0,
                    keyboard: true
                })
            )
        );
        assert_eq!(menu.key(key(ENTER, true)), (true, None));
        assert_eq!(menu.key(key(ENTER, false)), (true, None));
        assert!(!menu.visible);
    }

    #[test]
    fn click_requires_release_on_the_same_menu_entry() {
        let mut menu = Menu::default();
        let button = Point(TASK + 2, 201);
        let app = Point(TASK + 2, 190);
        assert_eq!(menu.pointer(button, 200, true), (true, None));
        assert_eq!(menu.pointer(button, 200, false), (true, None));
        assert!(menu.visible);
        assert_eq!(menu.pointer(app, 200, true), (true, None));
        assert_eq!(menu.pointer(Point(0, 0), 200, false), (true, None));
        assert!(menu.visible);
        assert_eq!(menu.pointer(app, 200, true), (true, None));
        assert_eq!(
            menu.pointer(app, 200, false),
            (
                true,
                Some(MenuAction::Launch {
                    index: 0,
                    keyboard: false
                })
            )
        );
        assert!(!menu.visible);
    }
}

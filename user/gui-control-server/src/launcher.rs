// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    components::Output,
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

/// The window slot that receives keyboard input. While a keyboard launch is
/// pending, the launched terminal (slot 0) receives keys typed after the
/// launch, so the first key is not lost before its first frame takes focus.
pub fn key_target(
    focus: Option<usize>,
    launch_pending: bool,
    terminal_connected: bool,
) -> Option<usize> {
    focus.or((launch_pending && terminal_connected).then_some(0))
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

    /// The Apps (start) button's default dock: the left end of the top bar
    /// (ADR-0031 section 1).
    pub const BUTTON: Rect = Rect(0, 0, TASK - 1, ROW_HEIGHT);

    /// The menu opens above the button, or below a button that has no room
    /// above it (the docked one in the top bar), and stays inside the output.
    pub fn menu_rect(&self, button: Rect, output: Output) -> Rect {
        let rows = ROW_HEIGHT * self.labels().len() as u32;
        let x = button.0.min(output.width.saturating_sub(WIDTH));
        let bottom = button.1.saturating_sub(PANEL_GAP);
        let below = button.1.saturating_add(button.3 + PANEL_GAP);
        if rows.saturating_add(output.floor()) > bottom
            && output.panel_y.saturating_sub(below) >= rows
        {
            return Rect(x, below, WIDTH, rows);
        }
        let height = rows.min(bottom);
        Rect(x, bottom - height, WIDTH, height)
    }

    /// Forget a press that a component move consumed.
    pub fn dismiss(&mut self) {
        self.close();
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
        button: Rect,
        output: Output,
        down: bool,
    ) -> (bool, Option<MenuAction>) {
        let point = Rect(cursor.0, cursor.1, 1, 1);
        let menu = self.menu_rect(button, output);
        let target = if button.intersect(point).is_some() {
            Target::Button
        } else if self.visible && menu.intersect(point).is_some() {
            let top = menu.1;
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

    fn output(panel_y: u32) -> Output {
        Output {
            width: 640,
            height: panel_y + ROW_HEIGHT,
            top: 0,
            panel_y,
        }
    }

    /// A button floating just above the bottom panel.
    fn bottom_button(panel_y: u32) -> Rect {
        Rect(TASK, panel_y, TASK - 1, ROW_HEIGHT)
    }

    #[test]
    fn the_docked_button_opens_the_menu_below_the_top_bar() {
        let menu = Menu::new(true);
        let output = Output {
            top: ROW_HEIGHT,
            ..output(456)
        };
        let rect = menu.menu_rect(Menu::BUTTON, output);
        assert_eq!(rect, Rect(0, ROW_HEIGHT + PANEL_GAP, WIDTH, 3 * ROW_HEIGHT));
        assert!(rect.intersect(Menu::BUTTON).is_none());
    }

    #[test]
    fn keys_after_a_keyboard_launch_reach_the_launched_terminal() {
        assert_eq!(key_target(None, true, true), Some(0));
        // No terminal connected yet, or no launch pending: nothing to type into.
        assert_eq!(key_target(None, true, false), None);
        assert_eq!(key_target(None, false, true), None);
        // A focused window always wins.
        assert_eq!(key_target(Some(3), true, true), Some(3));
    }

    #[test]
    fn a_button_press_taken_by_a_move_does_not_swallow_the_next_click() {
        let mut menu = Menu::default();
        let button = bottom_button(200);
        let on_button = Point(TASK + 2, 201);
        assert_eq!(
            menu.pointer(on_button, button, output(200), true),
            (true, None)
        );
        // The Apps button moved, so its release never reaches the menu.
        menu.dismiss();
        assert!(!menu.visible);
        assert_eq!(
            menu.pointer(on_button, button, output(200), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(on_button, button, output(200), false),
            (true, None)
        );
        assert!(menu.visible);
    }

    #[test]
    fn menu_follows_a_floating_button_and_stays_on_the_output() {
        let menu = Menu::new(true);
        let rows = ROW_HEIGHT * 3;
        // Room above: open above with the same gap as on the panel.
        let button = Rect(300, 200, TASK - 1, ROW_HEIGHT);
        assert_eq!(
            menu.menu_rect(button, output(456)),
            Rect(300, 200 - PANEL_GAP - rows, WIDTH, rows)
        );
        // Near the top: open below instead of into the top bar.
        let button = Rect(300, 8, TASK - 1, ROW_HEIGHT);
        let below = menu.menu_rect(button, output(456));
        assert_eq!(below, Rect(300, 8 + ROW_HEIGHT + PANEL_GAP, WIDTH, rows));
        assert!(below.intersect(button).is_none());
        // A menu above may not reach into the top bar either.
        let barred = Output {
            top: ROW_HEIGHT,
            ..output(456)
        };
        let button = Rect(300, 96, TASK - 1, ROW_HEIGHT);
        assert_eq!(
            menu.menu_rect(button, barred).1,
            96 + ROW_HEIGHT + PANEL_GAP
        );
        // At the right edge the menu shifts left instead of leaving the output.
        let button = Rect(640 - 71, 200, 71, ROW_HEIGHT);
        assert_eq!(menu.menu_rect(button, output(456)).0, 640 - WIDTH);
    }

    #[test]
    fn double_click_on_either_power_action_cannot_confirm_it() {
        let panel = 200;
        for row in [0, 1] {
            let mut menu = Menu::new(true);
            menu.visible = true;
            let Rect(x, y, _, _) = menu.menu_rect(bottom_button(panel), output(panel));
            let point = Point(x + 2, y + row * ROW_HEIGHT + 2);
            for down in [true, false, true, false] {
                assert_eq!(
                    menu.pointer(point, bottom_button(panel), output(panel), down),
                    (true, None)
                );
            }
        }
        let mut menu = Menu::new(true);
        menu.visible = true;
        let Rect(x, y, _, _) = menu.menu_rect(bottom_button(panel), output(panel));
        let restart = Point(x + 2, y + ROW_HEIGHT + 2);
        let confirm = Point(x + 2, y + 2 * ROW_HEIGHT + 2);
        menu.pointer(restart, bottom_button(panel), output(panel), true);
        assert_eq!(
            menu.pointer(restart, bottom_button(panel), output(panel), false),
            (true, None)
        );
        menu.pointer(confirm, bottom_button(panel), output(panel), true);
        assert_eq!(
            menu.pointer(confirm, bottom_button(panel), output(panel), false),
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
        let Rect(_, top, _, height) = Menu::default().menu_rect(bottom_button(200), output(200));
        assert_eq!(height, ROW_HEIGHT);
        assert_eq!(top + height, 196);
        assert!(
            Menu::default()
                .menu_rect(bottom_button(200), output(200))
                .intersect(bottom_button(200))
                .is_none()
        );
    }

    #[test]
    fn menu_rect_is_clipped_to_the_space_above_a_short_panel() {
        assert_eq!(
            Menu::default().menu_rect(bottom_button(5), output(5)),
            Rect(TASK, 0, WIDTH, 1)
        );
        assert_eq!(
            Menu::default().menu_rect(bottom_button(2), output(2)),
            Rect(TASK, 0, WIDTH, 0)
        );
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
        assert_eq!(
            menu.pointer(button, bottom_button(200), output(200), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(button, bottom_button(200), output(200), false),
            (true, None)
        );
        assert!(menu.visible);
        assert_eq!(
            menu.pointer(app, bottom_button(200), output(200), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(Point(0, 0), bottom_button(200), output(200), false),
            (true, None)
        );
        assert!(menu.visible);
        assert_eq!(
            menu.pointer(app, bottom_button(200), output(200), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(app, bottom_button(200), output(200), false),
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

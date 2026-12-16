// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    placement::{Point, TASK},
    rect::Rect,
    sak::KeyEvent,
};

const LEFT_SUPER: u16 = 0x15b;
const RIGHT_SUPER: u16 = 0x15c;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;
const WIDTH: u32 = 112;
const ROW_HEIGHT: u32 = 24;
const PANEL_GAP: u32 = 4;
pub const APPS: [(&str, u32); 1] = [("Terminal", 0)];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Button,
    App(usize),
    Outside,
}

#[derive(Default)]
pub struct Menu {
    pub visible: bool,
    held_super: u8,
    super_alone: bool,
    captured_keys: [u64; 8],
    forwarded_keys: [u64; 8],
    pressed: Option<Target>,
}

impl Menu {
    pub fn button_rect(panel_y: u32) -> Rect {
        Rect(TASK, panel_y, TASK - 1, ROW_HEIGHT)
    }

    pub fn menu_rect(panel_y: u32) -> Rect {
        let bottom = panel_y.saturating_sub(PANEL_GAP);
        let height = (ROW_HEIGHT * APPS.len() as u32).min(bottom);
        Rect(TASK, bottom - height, WIDTH, height)
    }

    pub fn key(&mut self, event: KeyEvent) -> (bool, Option<u32>) {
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
                    self.visible = !self.visible;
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
        if matches!(event.scancode, ENTER | ESCAPE) {
            self.visible = false;
        }
        (true, (event.scancode == ENTER).then_some(APPS[0].1))
    }

    pub fn pointer(&mut self, cursor: Point, panel_y: u32, down: bool) -> (bool, Option<u32>) {
        let point = Rect(cursor.0, cursor.1, 1, 1);
        let target = if Self::button_rect(panel_y).intersect(point).is_some() {
            Target::Button
        } else if self.visible && Self::menu_rect(panel_y).intersect(point).is_some() {
            let top = Self::menu_rect(panel_y).1;
            Target::App(((cursor.1 - top) / ROW_HEIGHT) as usize)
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
                    Target::Button => self.visible = !self.visible,
                    Target::Outside => self.visible = false,
                    Target::App(index) => {
                        self.visible = false;
                        return (true, Some(APPS[index].1));
                    }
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
        let Rect(_, top, _, height) = Menu::menu_rect(200);
        assert_eq!(height, ROW_HEIGHT);
        assert_eq!(top + height, 196);
        assert!(
            Menu::menu_rect(200)
                .intersect(Menu::button_rect(200))
                .is_none()
        );
    }

    #[test]
    fn menu_rect_is_clipped_to_the_space_above_a_short_panel() {
        assert_eq!(Menu::menu_rect(5), Rect(TASK, 0, WIDTH, 1));
        assert_eq!(Menu::menu_rect(2), Rect(TASK, 0, WIDTH, 0));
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
        assert_eq!(menu.key(key(ENTER, true)), (true, Some(0)));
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
        assert_eq!(menu.pointer(app, 200, false), (true, Some(0)));
        assert!(!menu.visible);
    }
}

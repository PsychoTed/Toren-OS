// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{input::Update, placement::Point, rect::Rect};
use libtoren::PowerAction;

pub const BUTTONS: [(Rect, &str, PowerAction); 2] = [
    (
        Rect(16, 24, 112, 24),
        "Power off (P)",
        PowerAction::PowerOff,
    ),
    (Rect(136, 24, 112, 24), "Restart (R)", PowerAction::Restart),
];

pub struct Controls {
    cursor: Point,
    moved: bool,
    pressed: Option<PowerAction>,
    down: bool,
    keys: [bool; 2],
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            cursor: Point(0, 8),
            moved: false,
            pressed: None,
            down: false,
            keys: [false; 2],
        }
    }
}

impl Controls {
    pub fn cursor(&self) -> Option<Point> {
        self.moved.then_some(self.cursor)
    }

    pub fn input(&mut self, event: Update, width: u32, height: u32) -> Option<PowerAction> {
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
                let current = BUTTONS.iter().find_map(|&(rect, _, action)| {
                    rect.intersect(Rect(x, y, 1, 1)).map(|_| action)
                });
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
                let index = match key.scancode {
                    0x19 => 0, // P
                    0x13 => 1, // R
                    _ => return None,
                };
                let was_down = core::mem::replace(&mut self.keys[index], key.pressed);
                (was_down && !key.pressed).then_some(BUTTONS[index].2)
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
        let mut view = Controls::default();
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
            delta: 125,
        });
        assert_eq!(input(button(false)), None);
        assert_eq!(input(button(true)), None);
        assert_eq!(input(button(false)), Some(PowerAction::Restart));
        assert_eq!(input(key(true)), None);
        assert_eq!(input(key(false)), Some(PowerAction::PowerOff));
        assert_eq!(view.cursor(), Some(Point(143, 28)));
    }
}

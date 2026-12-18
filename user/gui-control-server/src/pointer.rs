// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which window gets a pointer event (protocol version 9).
//!
//! Only the focused window hears the pointer, and only over its content
//! (below the compositor's title bar). A button pressed there grabs the
//! pointer for that window until every button it saw is released, so a drag
//! that leaves the window still ends with a Release. Everything else (title
//! bars, desktop components, the menu, trusted views) stays with the
//! compositor and never reaches a client.

use toren_gui_proto::{PointerButton, PointerEvent};

/// A window slot and a position in its surface coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct At {
    pub slot: usize,
    pub x: i32,
    pub y: i32,
}

/// At most two events per input: Leave for one window, then the event.
pub type Deliveries = [Option<(At, PointerEvent)>; 2];

#[derive(Default)]
pub struct Route {
    /// The window holding a grab and the buttons it saw pressed.
    grab: Option<(usize, u8)>,
    /// The window the pointer is over, as that window last heard it.
    inside: Option<usize>,
}

fn bit(button: PointerButton) -> u8 {
    1 << button as u8
}

impl Route {
    /// Forget all state, for focus changes and trusted views. The caller
    /// clears the window's queue, which sends Leave and releases keys.
    pub fn reset(&mut self) {
        self.grab = None;
        self.inside = None;
    }

    pub fn grabbed(&self) -> Option<usize> {
        self.grab.map(|(slot, _)| slot)
    }

    /// `under` is the focused window's content under the cursor, if any;
    /// `grabbed` is the position relative to the grabbing window.
    pub fn motion(&mut self, under: Option<At>, grabbed: Option<At>) -> Deliveries {
        if self.grab.is_some() {
            return [grabbed.map(|at| (at, PointerEvent::Motion)), None];
        }
        let leave = self.leave_unless(under.map(|at| at.slot));
        self.inside = under.map(|at| at.slot);
        [leave, under.map(|at| (at, PointerEvent::Motion))]
    }

    pub fn press(
        &mut self,
        button: PointerButton,
        under: Option<At>,
        grabbed: Option<At>,
    ) -> Deliveries {
        match (&mut self.grab, grabbed, under) {
            (Some((_, buttons)), Some(at), _) => {
                if *buttons & bit(button) != 0 {
                    return [None, None];
                }
                *buttons |= bit(button);
                [Some((at, PointerEvent::Press(button))), None]
            }
            (Some(_), None, _) => [None, None],
            (None, _, Some(at)) => {
                let leave = self.leave_unless(Some(at.slot));
                self.grab = Some((at.slot, bit(button)));
                self.inside = Some(at.slot);
                [leave, Some((at, PointerEvent::Press(button)))]
            }
            (None, _, None) => [None, None],
        }
    }

    pub fn release(
        &mut self,
        button: PointerButton,
        under: Option<At>,
        grabbed: Option<At>,
    ) -> Deliveries {
        let Some((slot, buttons)) = &mut self.grab else {
            return [None, None];
        };
        if *buttons & bit(button) == 0 {
            return [None, None];
        }
        let slot = *slot;
        *buttons &= !bit(button);
        let release = grabbed.map(|at| (at, PointerEvent::Release(button)));
        if *buttons != 0 {
            return [release, None];
        }
        self.grab = None;
        // The grab ended outside the window: it hears that it lost the pointer.
        if under.is_none_or(|at| at.slot != slot) {
            self.inside = None;
            return [
                release,
                Some((At { slot, x: 0, y: 0 }, PointerEvent::Leave)),
            ];
        }
        [release, None]
    }

    pub fn wheel(&mut self, steps: i32, under: Option<At>, grabbed: Option<At>) -> Deliveries {
        if steps == 0 {
            return [None, None];
        }
        let target = if self.grab.is_some() { grabbed } else { under };
        [target.map(|at| (at, PointerEvent::Wheel(steps))), None]
    }

    fn leave_unless(&self, slot: Option<usize>) -> Option<(At, PointerEvent)> {
        self.inside
            .filter(|&inside| Some(inside) != slot)
            .map(|slot| (At { slot, x: 0, y: 0 }, PointerEvent::Leave))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: PointerButton = PointerButton::Left;
    const RIGHT: PointerButton = PointerButton::Right;

    fn at(slot: usize, x: i32, y: i32) -> Option<At> {
        Some(At { slot, x, y })
    }

    #[test]
    fn hover_enters_and_leaves_one_window_at_a_time() {
        let mut route = Route::default();
        assert_eq!(route.motion(None, None), [None, None]);
        assert_eq!(
            route.motion(at(1, 2, 3), None),
            [
                None,
                Some((
                    At {
                        slot: 1,
                        x: 2,
                        y: 3
                    },
                    PointerEvent::Motion
                ))
            ]
        );
        assert_eq!(
            route.motion(at(2, 4, 5), None),
            [
                Some((
                    At {
                        slot: 1,
                        x: 0,
                        y: 0
                    },
                    PointerEvent::Leave
                )),
                Some((
                    At {
                        slot: 2,
                        x: 4,
                        y: 5
                    },
                    PointerEvent::Motion
                )),
            ]
        );
        assert_eq!(
            route.motion(None, None),
            [
                Some((
                    At {
                        slot: 2,
                        x: 0,
                        y: 0
                    },
                    PointerEvent::Leave
                )),
                None
            ]
        );
        assert_eq!(route.motion(None, None), [None, None]);
    }

    #[test]
    fn a_press_grabs_until_every_button_is_released() {
        let mut route = Route::default();
        assert_eq!(route.press(LEFT, None, None), [None, None]);
        route.press(LEFT, at(1, 5, 5), None);
        assert_eq!(route.grabbed(), Some(1));
        // Outside the window, motion still goes to it, in its coordinates.
        assert_eq!(
            route.motion(None, at(1, -4, 90)),
            [
                Some((
                    At {
                        slot: 1,
                        x: -4,
                        y: 90
                    },
                    PointerEvent::Motion
                )),
                None
            ]
        );
        assert_eq!(
            route.press(RIGHT, None, at(1, -4, 90)),
            [
                Some((
                    At {
                        slot: 1,
                        x: -4,
                        y: 90
                    },
                    PointerEvent::Press(RIGHT)
                )),
                None
            ]
        );
        // A second press of a held button and a release of one never pressed
        // are dropped.
        assert_eq!(route.press(RIGHT, None, at(1, 0, 0)), [None, None]);
        assert_eq!(
            route.release(PointerButton::Middle, None, at(1, 0, 0)),
            [None, None]
        );
        assert_eq!(
            route.release(LEFT, None, at(1, -4, 90)),
            [
                Some((
                    At {
                        slot: 1,
                        x: -4,
                        y: 90
                    },
                    PointerEvent::Release(LEFT)
                )),
                None
            ]
        );
        assert_eq!(route.grabbed(), Some(1));
        assert_eq!(
            route.release(RIGHT, None, at(1, -4, 90)),
            [
                Some((
                    At {
                        slot: 1,
                        x: -4,
                        y: 90
                    },
                    PointerEvent::Release(RIGHT)
                )),
                Some((
                    At {
                        slot: 1,
                        x: 0,
                        y: 0
                    },
                    PointerEvent::Leave
                )),
            ]
        );
        assert_eq!(route.grabbed(), None);
        assert_eq!(route.motion(None, None), [None, None]);
    }

    #[test]
    fn wheel_follows_the_grab_and_zero_steps_are_dropped() {
        let mut route = Route::default();
        assert_eq!(route.wheel(1, None, None), [None, None]);
        assert_eq!(route.wheel(0, at(1, 1, 1), None), [None, None]);
        assert_eq!(
            route.wheel(-2, at(1, 1, 1), None),
            [
                Some((
                    At {
                        slot: 1,
                        x: 1,
                        y: 1
                    },
                    PointerEvent::Wheel(-2)
                )),
                None
            ]
        );
        route.press(LEFT, at(1, 1, 1), None);
        assert_eq!(
            route.wheel(3, at(2, 0, 0), at(1, 9, 9)),
            [
                Some((
                    At {
                        slot: 1,
                        x: 9,
                        y: 9
                    },
                    PointerEvent::Wheel(3)
                )),
                None
            ]
        );
        route.reset();
        assert_eq!(route.grabbed(), None);
    }
}

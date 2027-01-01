// SPDX-License-Identifier: MIT OR Apache-2.0

//! The seat (`wl_seat`) and its mouse (`wl_pointer`; the keyboard is in `keys.rs`). The program hears of it only while it is over one of its windows, and
//! what it looks like there is up to the host.

use super::{Client, Done, Host, Kind, MAX_OUTPUT, NO_METHOD, NO_OBJECT, Window, fault};
use crate::surface::{Place, units};
use crate::wire::{Arguments, event};
use crate::{PIXEL, PointerShape};
use alloc::vec::Vec;

/// A program that is so many bytes behind misses motions, which the next one makes up for.
const BUSY: usize = 1 << 16;
/// Units of the program for one step of the wheel, as in Weston.
const STEP: i32 = 10;
/// The version that has `frame`, and what the wheel's steps are.
const FRAMES: u32 = 5;

/// `wl_seat.capability`.
const POINTER: u32 = 1;
const KEYBOARD: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PointerEvent {
    Motion,
    /// And whether it is down.
    Button(Button, bool),
    /// So many steps of the wheel, away from the user if positive.
    Wheel(i32),
    /// It is over the window no more. The program counts all buttons as released.
    Leave,
}

/// Where the mouse is.
#[derive(Default)]
pub struct Pointer {
    over: Option<Over>,
    /// In 256ths of the program's units, from the corner of the surface's picture.
    place: [i32; 2],
    /// How many buttons are down: until all are released the mouse belongs to the same surface.
    down: u32,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Over {
    window: Window,
    /// The window's own, or a part of it.
    surface: u32,
}

impl Pointer {
    /// The surface of the window that it is over.
    pub fn over_part(&self, window: Window) -> Option<u32> {
        let over = self.over.filter(|over| over.window == window);
        over.map(|over| over.surface)
    }

    pub(super) fn over_window(&self) -> Option<Window> {
        self.over.map(|over| over.window)
    }

    /// The surface is gone, and the program knows.
    pub fn forget(&mut self, surface: u32) {
        if self.over.is_some_and(|over| over.surface == surface) {
            (self.over, self.down) = (None, 0);
        }
    }
}

impl<H: Host> Client<H> {
    /// The user moved or used the mouse, at `milliseconds` of any clock. `place` is in 256ths of the program's units,
    /// from the corner of the window, and can be outside while a button is down.
    pub fn pointer(
        &mut self,
        window: Window,
        place: [i32; 2],
        what: PointerEvent,
        milliseconds: u32,
    ) {
        let behind = self.output.len();
        if behind > MAX_OUTPUT || behind > BUSY && what == PointerEvent::Motion {
            return;
        }
        if what == PointerEvent::Leave {
            self.pointer_leaves(window);
            return;
        }
        let surface = self.surfaces.get(&window);
        let Some((surface, (view, _))) = surface.and_then(|s| Some((s, s.view?))) else {
            return;
        };
        // The window shows the picture without the program's own shadows.
        let corner = |n: u32| {
            let place = u64::from(n).saturating_mul(256 * u64::from(PIXEL));
            let units = place.checked_div(surface.scale.into()).unwrap_or(0);
            i32::try_from(units).unwrap_or(i32::MAX)
        };
        let [left, top] = [view.x, view.y].map(corner);
        let [x, y] = place;
        let place = [x.saturating_add(left), y.saturating_add(top)];
        let (surface, place) = self.part_at(window, place);
        let before = core::mem::replace(&mut self.pointer.place, place);
        let pointers = self.pointers();
        let over = Over { window, surface };
        if self.pointer.over != Some(over) {
            if let Some(other) = self.pointer.over {
                self.pointer_leaves(other.window);
            }
            self.pointer.over = Some(over);
            for (pointer, _) in &pointers {
                self.pointer_enters(*pointer, surface);
            }
        } else if place != before {
            for (pointer, _) in &pointers {
                event(&mut self.output, *pointer, 2, |e| {
                    e.uint(milliseconds);
                    place.into_iter().for_each(|n| e.int(n));
                });
            }
            let [x, y] = place;
            let by = [x.saturating_sub(before[0]), y.saturating_sub(before[1])];
            self.tell_moves(by, milliseconds);
        }
        match what {
            PointerEvent::Motion | PointerEvent::Leave => {}
            PointerEvent::Button(button, down) => {
                let count = self.pointer.down;
                self.pointer.down = if down {
                    count.saturating_add(1)
                } else {
                    count.saturating_sub(1)
                };
                let serial = self.next_serial();
                // Linux's numbers for them.
                let button = match button {
                    Button::Left => 0x110,
                    Button::Right => 0x111,
                    Button::Middle => 0x112,
                };
                for (pointer, _) in &pointers {
                    event(&mut self.output, *pointer, 3, |e| {
                        let words = [serial, milliseconds, button, down.into()];
                        words.into_iter().for_each(|word| e.uint(word));
                    });
                }
            }
            PointerEvent::Wheel(steps) => {
                // The program counts towards the user.
                let steps = steps.saturating_neg();
                for (pointer, version) in &pointers {
                    if *version >= FRAMES {
                        // It is a wheel, and turned by so much.
                        event(&mut self.output, *pointer, 6, |e| e.uint(0));
                        event(&mut self.output, *pointer, 8, |e| {
                            e.uint(0);
                            e.int(steps);
                        });
                    }
                    event(&mut self.output, *pointer, 4, |e| {
                        e.uint(milliseconds);
                        e.uint(0);
                        e.int(steps.saturating_mul(STEP).saturating_mul(256));
                    });
                }
            }
        }
        self.end_frame(&pointers);
    }

    /// The surface of the window that the mouse is over, and where, if it is at `place` in the window's own one.
    fn part_at(&self, window: Window, place: [i32; 2]) -> (u32, [i32; 2]) {
        let shown = self.surfaces.get(&window).map(|window| &window.shown);
        let places = shown.into_iter().flatten().map(|(place, _)| place);
        let from = |at: [i32; 2]| {
            let [x, y] = at.map(|n| n.saturating_mul(256));
            [place[0].saturating_sub(x), place[1].saturating_sub(y)]
        };
        let is_there = |part: &&Place| {
            let Some(surface) = self.surfaces.get(&part.surface) else {
                return false;
            };
            if self.pointer.down > 0
                && let Some(over) = self.pointer.over_part(window)
            {
                return part.surface == over;
            }
            let [x, y] = from(part.at).map(|n| n >> 8);
            let shown = surface.held.as_ref().and(surface.view);
            let size =
                shown.map(|(_, fit)| [fit.width, fit.height].map(|n| units(n, fit.scale).max(1)));
            let takes = surface
                .input
                .as_ref()
                .is_none_or(|input| input.contains(x, y));
            takes && size.is_some_and(|[w, h]| (0..w).contains(&x) && (0..h).contains(&y))
        };
        let found = places.rev().find(is_there);
        found.map_or((window, place), |part| (part.surface, from(part.at)))
    }

    /// The program's `wl_pointer`s, with their versions.
    fn pointers(&self) -> Vec<(u32, u32)> {
        let objects = self.objects.iter();
        objects
            .filter_map(|(object, kind)| match kind {
                Kind::Pointer(version) => Some((*object, *version)),
                _ => None,
            })
            .collect()
    }

    fn pointer_enters(&mut self, pointer: u32, surface: u32) {
        let (serial, place) = (self.next_serial(), self.pointer.place);
        event(&mut self.output, pointer, 0, |e| {
            e.uint(serial);
            e.uint(surface);
            place.into_iter().for_each(|n| e.int(n));
        });
    }

    /// If it is there. Also for a window that shows nothing any more, while its surface is still there.
    pub(super) fn pointer_leaves(&mut self, window: Window) {
        let Some(surface) = self.pointer.over_part(window) else {
            return;
        };
        (self.pointer.over, self.pointer.down) = (None, 0);
        let (serial, pointers) = (self.next_serial(), self.pointers());
        for (pointer, _) in &pointers {
            event(&mut self.output, *pointer, 1, |e| {
                e.uint(serial);
                e.uint(surface);
            });
        }
        self.end_frame(&pointers);
    }

    /// What came since the last one belongs together.
    fn end_frame(&mut self, pointers: &[(u32, u32)]) {
        for (pointer, _) in pointers.iter().filter(|(_, version)| *version >= FRAMES) {
            event(&mut self.output, *pointer, 5, |_| ());
        }
    }

    pub(super) fn describe_seat(&mut self, seat: u32, version: u32) {
        event(&mut self.output, seat, 0, |e| e.uint(POINTER | KEYBOARD));
        if version >= 2 {
            event(&mut self.output, seat, 1, |e| e.string("seat0"));
        }
    }

    pub(super) fn answer_seat(
        &mut self,
        host: &mut H,
        object: u32,
        version: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                let pointer = args.uint()?;
                self.add(pointer, Kind::Pointer(version))?;
                if let Some(over) = self.pointer.over {
                    self.pointer_enters(pointer, over.surface);
                    self.end_frame(&[(pointer, version)]);
                }
            }
            1 => {
                let keyboard = args.uint()?;
                self.new_keyboard(host, keyboard, version)?;
            }
            // It was told so.
            2 => return fault(object, 0, "there is no touch screen"),
            3 => self.remove(object),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_pointer(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                let (_, number, _) = (args.uint()?, args.uint()?, args.ints::<2>()?);
                // The host shows its own.
                if number == 0 {
                    self.pointer_looks(host, PointerShape::Arrow);
                    return Ok(());
                }
                match self.surfaces.get_mut(&number) {
                    Some(surface) if surface.xdg.is_none() && surface.sub.is_none() => {
                        surface.is_cursor = true;
                        self.pointer_looks(host, PointerShape::Arrow);
                    }
                    Some(_) => {
                        return fault(
                            object,
                            0,
                            "a part of a window cannot be the mouse's picture",
                        );
                    }
                    None => return fault(super::DISPLAY, NO_OBJECT, "no such surface"),
                }
            }
            1 => self.remove(object),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

//! What games ask of the mouse besides where it is: how far it moved (`zwp_relative_pointer_manager_v1`), and to be held
//! in one place or inside a window (`zwp_pointer_constraints_v1`).
//!
//! The mouse is never held: it stays the user's. The protocol leaves that to the server, and a program is told when
//! it begins, so here it just hears nothing. Wine opens no window at all without the two protocols.

use super::{Client, DISPLAY, Done, Host, Kind, NO_METHOD, NO_OBJECT, fault};
use crate::wire::{Arguments, event};
use alloc::vec::Vec;

impl<H: Host> Client<H> {
    pub(super) fn answer_moves(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (moves, pointer) = (args.uint()?, args.uint()?);
                self.known_pointer(pointer)?;
                self.add(moves, Kind::Moves(pointer))?;
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// The mouse moved by so much, in 256ths of the program's units.
    pub(super) fn tell_moves(&mut self, by: [i32; 2], milliseconds: u32) {
        let objects = self.objects.iter();
        let told: Vec<u32> = objects
            .filter(|(_, kind)| matches!(kind, Kind::Moves(pointer) if self.known_pointer(*pointer).is_ok()))
            .map(|(object, _)| *object)
            .collect();
        let microseconds = u64::from(milliseconds).saturating_mul(1000);
        for object in told {
            event(&mut self.output, object, 0, |e| {
                e.uint((microseconds >> 32) as u32);
                e.uint(microseconds as u32);
                // Once as it is, and once without what the system adds to fast moves, which is not known here.
                by.into_iter().chain(by).for_each(|n| e.int(n));
            });
        }
    }

    pub(super) fn answer_holds(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 | 2 => {
                let (hold, surface, pointer) = (args.uint()?, args.uint()?, args.uint()?);
                self.known_pointer(pointer)?;
                self.known_region(args.uint()?)?;
                if !matches!(args.uint()?, 1 | 2) {
                    return fault(DISPLAY, NO_METHOD, "no such lifetime");
                }
                let Some(surface) = self.surfaces.get_mut(&surface) else {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                };
                if surface.hold.is_some() {
                    return fault(object, 1, "the mouse is held there already");
                }
                surface.hold = Some(hold);
                self.add(
                    hold,
                    Kind::Hold {
                        in_place: opcode == 1,
                    },
                )?;
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_hold(
        &mut self,
        object: u32,
        in_place: bool,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match (opcode, in_place) {
            (0, _) => {
                for surface in self.surfaces.values_mut() {
                    surface.hold.take_if(|hold| *hold == object);
                }
                self.remove(object);
            }
            // Where the program shows a mouse of its own.
            (1, true) => drop(args.ints::<2>()?),
            (1, false) | (2, true) => self.known_region(args.uint()?)?,
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn known_pointer(&self, pointer: u32) -> Done {
        match self.objects.get(&pointer) {
            Some(Kind::Pointer(_)) => Ok(()),
            _ => fault(DISPLAY, NO_OBJECT, "no such mouse"),
        }
    }

    /// 0 is for all of the surface.
    fn known_region(&self, region: u32) -> Done {
        if region != 0 && !self.regions.contains_key(&region) {
            return fault(DISPLAY, NO_OBJECT, "no such region");
        }
        Ok(())
    }
}

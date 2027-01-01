// SPDX-License-Identifier: MIT OR Apache-2.0

//! The screen's scale where it is no whole number (`wp_fractional_scale_v1`). A program that knows of it draws each
//! picture in the pixels that the screen has, and says with `wp_viewport` how large it is meant to be. One that does
//! not know of it draws for the next whole number, which at 125 % is two and a half times as many pixels.
//!
//! Written from the protocol's description, `fractional-scale-v1.xml`.

use super::{Client, DISPLAY, Done, Host, Kind, NO_METHOD, NO_OBJECT, fault};
use crate::wire::{Arguments, event};

impl<H: Host> Client<H> {
    pub(super) fn answer_fractions(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (fraction, number) = (args.uint()?, args.uint()?);
                let Some(surface) = self.surfaces.get_mut(&number) else {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                };
                if surface.fraction.is_some() {
                    return fault(object, 0, "the surface knows its scale already");
                }
                surface.fraction = Some(fraction);
                self.add(fraction, Kind::Fraction(number))?;
                let scale = self.screen.scale;
                event(&mut self.output, fraction, 0, |e| e.uint(scale));
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn end_fraction(&mut self, object: u32, number: u32) {
        // The number can be another surface's by now.
        if let Some(surface) = self.surfaces.get_mut(&number)
            && surface.fraction == Some(object)
        {
            surface.fraction = None;
        }
        self.remove(object);
    }
}

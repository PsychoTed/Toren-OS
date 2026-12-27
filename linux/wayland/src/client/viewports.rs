// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pictures that are shown in part, or in another size (`wp_viewporter`): for video, and for programs that draw for a
//! screen whose scale is no whole number. Wine 10 opens no window at all without it.
//!
//! Written from the protocol's description, `viewporter.xml`.

use super::{Client, DISPLAY, Done, Host, Kind, NO_METHOD, NO_OBJECT, fault};
use crate::wire::Arguments;

const BAD_VALUE: u32 = 0;
const NO_SURFACE: u32 = 3;
/// -1 in 256ths.
const NO_CROP: i32 = -256;

impl<H: Host> Client<H> {
    pub(super) fn answer_viewports(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (viewport, number) = (args.uint()?, args.uint()?);
                let Some(surface) = self.surfaces.get_mut(&number) else {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                };
                if surface.viewport.is_some() {
                    return fault(object, 0, "the surface has a viewport already");
                }
                surface.viewport = Some(viewport);
                self.add(viewport, Kind::Viewport(number))?;
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// What it asks for is in use from the surface's next `commit` on, as is that it is gone.
    pub(super) fn answer_viewport(
        &mut self,
        object: u32,
        number: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let surface = self.surfaces.get_mut(&number);
        // The number can be another surface's by now.
        let surface = surface.filter(|surface| surface.viewport == Some(object));
        if opcode == 0 {
            if let Some(surface) = surface {
                surface.viewport = None;
                (surface.next.crop, surface.next.size) = (Some(None), Some(None));
            }
            self.remove(object);
            return Ok(());
        }
        let Some(surface) = surface else {
            return fault(object, NO_SURFACE, "its surface is gone");
        };
        match opcode {
            1 => {
                let crop: [i32; 4] = args.ints()?;
                surface.next.crop = Some(match crop {
                    [NO_CROP, NO_CROP, NO_CROP, NO_CROP] => None,
                    [x, y, width, height] if x.min(y) >= 0 && width.min(height) > 0 => {
                        Some(crop.map(i32::unsigned_abs))
                    }
                    _ => return fault(object, BAD_VALUE, "no such part of a picture"),
                });
            }
            2 => {
                let size: [i32; 2] = args.ints()?;
                surface.next.size = Some(match size {
                    [-1, -1] => None,
                    [width, height] if width.min(height) > 0 => Some(size.map(i32::unsigned_abs)),
                    _ => return fault(object, BAD_VALUE, "no such size"),
                });
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }
}

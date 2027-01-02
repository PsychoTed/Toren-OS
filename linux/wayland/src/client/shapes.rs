// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the mouse looks like (`wp_cursor_shape_manager_v1`): the program names a shape, and the host draws its own. A
//! picture that the program makes of it (`wl_pointer.set_cursor`) is never shown, and then the shape is the arrow.
//!
//! Written from the protocol's description, `cursor-shape-v1.xml`.

use super::{Client, Done, Host, Kind, NO_METHOD, fault};
use crate::PointerShape;
use crate::wire::Arguments;

/// `wp_cursor_shape_device_v1.shape`, in version 1.
fn shape(number: u32) -> Option<PointerShape> {
    Some(match number {
        // pointer
        4 => PointerShape::Hand,
        // text, vertical_text
        9 | 10 => PointerShape::Text,
        // e_resize, w_resize, ew_resize, col_resize
        18 | 25 | 26 | 30 => PointerShape::Horizontal,
        // n_resize, s_resize, ns_resize, row_resize
        19 | 22 | 27 | 31 => PointerShape::Vertical,
        // ne_resize, sw_resize, nesw_resize
        20 | 24 | 28 => PointerShape::Rising,
        // nw_resize, se_resize, nwse_resize
        21 | 23 | 29 => PointerShape::Falling,
        // Those that Toren has nothing for.
        1..=34 => PointerShape::Arrow,
        _ => return None,
    })
}

impl<H: Host> Client<H> {
    pub(super) fn answer_shapes(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (device, pointer) = (args.uint()?, args.uint()?);
                self.known_pointer(pointer)?;
                self.add(device, Kind::ShapeDevice)?;
            }
            // There are no pens, so the program has none to name.
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_shape(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (_serial, number) = (args.uint()?, args.uint()?);
                let Some(shape) = shape(number) else {
                    return fault(object, 1, "no such shape");
                };
                self.pointer_looks(host, shape);
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// Only over the program's own windows, so it does not count while the mouse is elsewhere.
    pub(super) fn pointer_looks(&mut self, host: &mut H, shape: PointerShape) {
        if let Some(window) = self.pointer.over_window() {
            host.set_pointer(window, shape);
        }
    }
}

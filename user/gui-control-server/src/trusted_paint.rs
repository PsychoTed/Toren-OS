// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the panels that the compositor asks questions in look like, all of them, in the fixed colours of a trusted
//! surface and never the theme's.
//!
//! A letter that the font lacks must not stop the compositor, so the errors of `text_in` are dropped here.

use crate::display::Display;
use crate::rect::Rect;
use crate::trusted_colors::TRUSTED;
use libtoren::Error;

/// The panel itself, with the border that sets it apart from windows.
pub fn frame(display: &Display, Rect(x, y, w, h): Rect) -> Result<(), Error> {
    display.fill_rect(x, y, w, h, TRUSTED.accent)?;
    display.fill_rect(x + 2, y + 2, w - 4, h - 4, TRUSTED.background)
}

/// A button, 24 pixels high.
pub fn button(display: &Display, rect: Rect, label: &str, pressed: bool) -> Result<(), Error> {
    let Rect(x, y, w, h) = rect;
    let ink = if pressed {
        TRUSTED.surface
    } else {
        TRUSTED.surface_raised
    };
    display.fill_rect(x, y, w, h, ink)?;
    let _ = display.text_in(x + 4, y + 4, w - 8, label, TRUSTED.text);
    Ok(())
}

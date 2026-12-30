// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draws the volume panel (`volume_view`), a trusted surface as in `trusted_paint`.

use crate::display::Display;
use crate::i18n::text;
use crate::rect::Rect;
use crate::trusted_colors::TRUSTED;
use crate::trusted_paint;
use crate::volume_view::{Hit, Panel};
use libtoren::Error;

pub fn draw(display: &Display, panel: &Panel, place: Rect) -> Result<(), Error> {
    let Rect(x, y, width, _) = place;
    trusted_paint::frame(display, place)?;
    let (left, room) = (x + 12, width - 24);
    // A letter that the font lacks must not stop the compositor: the errors of `text_in` are dropped.
    let line = |x: u32, y: u32, width: u32, text: &str, colour| {
        let _ = display.text_in(x, y, width, text, colour);
    };
    // The same mark as in the title bar of a trusted window, which no program can draw there.
    let mark = text("window-trusted-mark");
    line(left, y + 8, room, mark, TRUSTED.accent);
    let after = display.text_width(mark) + 8;
    let title = text("volume-title");
    line(
        left + after,
        y + 8,
        room - after,
        title,
        TRUSTED.text_bright,
    );
    line(left, y + 32, room, text(panel.line()), TRUSTED.text);
    if let Some(volume) = panel.volume() {
        let digit = |unit| b'0' + volume.percent / unit % 10;
        let number = [digit(100), digit(10), digit(1), b' ', b'%'];
        let skip = (0..2).take_while(|at| number[*at] == b'0').count();
        let number = core::str::from_utf8(&number[skip..]).unwrap_or("");
        let wide = display.text_width(number);
        line(
            left + room - wide,
            y + 32,
            wide,
            number,
            TRUSTED.text_bright,
        );
    }
    if let Some((Rect(sx, sy, length, high), filled)) = panel.slider(place) {
        display.fill_rect(sx, sy, length, high, TRUSTED.surface_raised)?;
        let muted = panel.volume().is_some_and(|volume| volume.muted);
        let ink = if muted {
            TRUSTED.text_dim
        } else {
            TRUSTED.accent
        };
        display.fill_rect(sx, sy, filled, high, ink)?;
        // The knob stays inside the panel at both ends.
        display.fill_rect(sx + filled - 4, sy - 6, 8, high + 12, TRUSTED.text_bright)?;
    }
    // Somebody who listens through the screen would look for a fault otherwise.
    line(left, y + 82, room, text("volume-outputs"), TRUSTED.text);
    if let Some((rect, label)) = panel.switch(place) {
        let pressed = panel.pressed() == Some(Hit::Switch);
        trusted_paint::button(display, rect, text(label), pressed)?;
    }
    Ok(())
}

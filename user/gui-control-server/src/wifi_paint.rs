// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draws the Wi-Fi panel (`wifi_view`), a trusted surface as in `trusted_paint`.

use crate::display::Display;
use crate::i18n::text;
use crate::rect::Rect;
use crate::trusted_colors::TRUSTED;
use crate::trusted_paint;
use crate::wifi_view::{Button, HEAD, Hit, Name, Page, Panel, ROW, WARNING, protocol::NAME_MAX};
use libtoren::Error;

/// One letter of the font, at most: the space between two texts.
const LETTER: u32 = 8;
const STARS: &str = "***************************************************************";

pub fn draw(display: &Display, panel: &Panel, place: Rect) -> Result<(), Error> {
    let Rect(x, y, width, height) = place;
    trusted_paint::frame(display, place)?;
    let (left, room) = (x + 12, width - 24);
    // A letter that the font lacks must not stop the compositor: the errors of `text_in` are dropped.
    let line = |x: u32, y: u32, width: u32, text: &str, colour| {
        let _ = display.text_in(x, y, width, text, colour);
    };
    let name_line = |x: u32, y: u32, width: u32, name: &Name, colour| {
        line(x, y, width, name.show(&mut [0; NAME_MAX]), colour);
    };
    // The same mark as in the title bar of a trusted window, which no program can draw there.
    let mark = text("window-trusted-mark");
    line(left, y + 8, room, mark, TRUSTED.accent);
    let after = display.text_width(mark) + LETTER;
    line(
        left + after,
        y + 8,
        room - after,
        "Wi-Fi",
        TRUSTED.text_bright,
    );

    let (state, name) = panel.state();
    let state = text(state);
    line(left, y + 30, room, state, TRUSTED.text);
    if let Some(name) = name {
        let after = display.text_width(state) + LETTER;
        name_line(
            left + after,
            y + 30,
            room - after,
            name,
            TRUSTED.text_bright,
        );
    }

    let top = y + HEAD;
    match panel.page() {
        Page::Nothing => {}
        Page::List => {
            for (number, Rect(rx, ry, rw, _), network) in panel.rows(place) {
                let marked =
                    panel.selected() == Some(number) || panel.pressed() == Some(Hit::Row(number));
                if marked {
                    display.fill_rect(rx, ry + 1, rw, ROW - 2, TRUSTED.surface_raised)?;
                    display.fill_rect(rx, ry + 4, 3, 16, TRUSTED.accent)?;
                }
                // Four bars. Those that are missing are a dim foot, so it does not take the colour to read them.
                for bar in 0..4u32 {
                    let high = 4 + 3 * bar;
                    let full = u32::from(network.strength) > bar * 25;
                    let (high, ink) = if full {
                        (high, TRUSTED.text_bright)
                    } else {
                        (2, TRUSTED.text_dim)
                    };
                    display.fill_rect(rx + 8 + bar * 5, ry + 18 - high, 3, high, ink)?;
                }
                let label = network.label().map(text);
                let wide = label.map_or(0, |label| display.text_width(label));
                let end = rx + rw - 8;
                let ink = if marked {
                    TRUSTED.text_bright
                } else {
                    TRUSTED.text
                };
                let start = rx + 36;
                let names = (end - wide).saturating_sub(start + LETTER);
                name_line(start, ry + 4, names, &network.name, ink);
                if let Some(label) = label {
                    line(end - wide, ry + 4, wide, label, TRUSTED.accent);
                }
            }
            if panel.overflows() {
                let track = height - HEAD - panel.foot();
                let (start, length) = panel.view();
                let bar = x + width - 7;
                display.fill_rect(bar, top, 3, track, TRUSTED.surface_raised)?;
                let (from, high) = (track * start / 1000, (track * length / 1000).max(8));
                let from = from.min(track - high);
                display.fill_rect(bar, top + from, 3, high, TRUSTED.accent)?;
            }
        }
        Page::Password => {
            line(left, top, room, text("wifi-password"), TRUSTED.text);
            name_line(left, top + 20, room, panel.target(), TRUSTED.text_bright);
            display.fill_rect(left, top + 44, room, 24, TRUSTED.surface_raised)?;
            // As many as fit, and a cursor.
            let stars = panel.typed().min((room as usize - 16) / LETTER as usize);
            let field = left + 4;
            line(
                field,
                top + 48,
                room - 8,
                &STARS[..stars],
                TRUSTED.text_bright,
            );
            let cursor = display.text_width(&STARS[..stars]);
            display.fill_rect(field + cursor + 1, top + 48, 1, 16, TRUSTED.accent)?;
        }
    }

    if let Some(warning) = panel.warning() {
        let at = y + height - 53 - WARNING;
        line(left, at, room, text(warning), TRUSTED.text_bright);
    }
    if let Some(note) = panel.note() {
        line(left, y + height - 53, room, text(note), TRUSTED.text_bright);
    }
    for (rect, button, label) in panel.buttons(place) {
        let pressed = panel.pressed() == Some(Hit::Button(button));
        if button == Button::Keep {
            // A box, filled when it is chosen, and what it means.
            let Rect(x, y, width, _) = rect;
            display.fill_rect(x + 4, y + 3, 14, 14, TRUSTED.text)?;
            display.fill_rect(x + 5, y + 4, 12, 12, TRUSTED.background)?;
            if panel.keeps() == Some(true) {
                display.fill_rect(x + 7, y + 6, 8, 8, TRUSTED.accent)?;
            }
            let ink = if pressed {
                TRUSTED.text_bright
            } else {
                TRUSTED.text
            };
            line(x + 26, y + 2, width - 26, text(label), ink);
            continue;
        }
        trusted_paint::button(display, rect, text(label), pressed)?;
    }
    Ok(())
}

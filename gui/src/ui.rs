// SPDX-License-Identifier: MIT OR Apache-2.0

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

use crate::{Damage, Error, Frame, FrameId, Surface};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Locale {
    English,
    Swedish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Message {
    WindowTitle,
    Accept,
    Cancel,
}

impl Message {
    pub fn text(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::WindowTitle, Locale::English) => "Choose an action",
            (Self::WindowTitle, Locale::Swedish) => "Välj en åtgärd",
            (Self::Accept, Locale::English) => "Accept",
            (Self::Accept, Locale::Swedish) => "Bekräfta",
            (Self::Cancel, Locale::English) => "Cancel",
            (Self::Cancel, Locale::Swedish) => "Avbryt",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Tab,
    ShiftTab,
    Enter,
    Space,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Accept,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SemanticNode {
    pub action: Action,
    pub name: Message,
    pub focused: bool,
}

/// Window root and its ordered button children.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SemanticWindow {
    pub name: Message,
    pub buttons: [SemanticNode; 2],
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: [u8; 3],
    pub normal: [u8; 3],
    pub bright: [u8; 3],
    pub dim: [u8; 3],
    pub green: [u8; 3],
    pub cyan: [u8; 3],
    pub yellow: [u8; 3],
    pub red: [u8; 3],
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: [0x10, 0x14, 0x1c],
            normal: [0xc8, 0xcc, 0xd4],
            bright: [0xff, 0xff, 0xff],
            dim: [0x6b, 0x72, 0x80],
            green: [0x5f, 0xd3, 0x8d],
            cyan: [0x56, 0xc8, 0xe8],
            yellow: [0xf2, 0xc1, 0x4e],
            red: [0xff, 0x6b, 0x6b],
        }
    }
}

/// One window with two keyboard-focusable buttons.
pub struct Demo {
    locale: Locale,
    theme: Theme,
    focus: usize,
    dirty: bool,
}

const BUTTONS: [(Action, Message); 2] = [
    (Action::Accept, Message::Accept),
    (Action::Cancel, Message::Cancel),
];

impl Demo {
    pub fn new(locale: Locale, theme: Theme) -> Self {
        Self {
            locale,
            theme,
            focus: 0,
            dirty: true,
        }
    }

    pub fn semantic_tree(&self) -> SemanticWindow {
        SemanticWindow {
            name: Message::WindowTitle,
            buttons: core::array::from_fn(|i| SemanticNode {
                action: BUTTONS[i].0,
                name: BUTTONS[i].1,
                focused: i == self.focus,
            }),
        }
    }

    pub fn key(&mut self, key: Key) -> Option<Action> {
        match key {
            Key::Tab | Key::ShiftTab => {
                // In a two-button cycle either direction reaches the other button.
                self.focus = 1 - self.focus;
                self.invalidate();
                None
            }
            Key::Enter | Key::Space => Some(BUTTONS[self.focus].0),
        }
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Submit only on damage, and keep damage pending on a failed submission.
    pub fn draw(&mut self, surface: &mut impl Surface) -> Result<Option<FrameId>, Error> {
        if !self.dirty {
            return Ok(None);
        }
        let mut frame = surface.acquire()?;
        let id = frame.id;
        let size = frame.size;
        if let Err(error) = self.paint(&mut frame) {
            surface.cancel(id)?;
            return Err(error);
        }
        if let Err(error) = surface.commit(id, Damage { x: 0, y: 0, size }) {
            surface.cancel(id)?;
            return Err(error);
        }
        self.dirty = false;
        Ok(Some(id))
    }

    fn paint(&self, frame: &mut Frame<'_>) -> Result<(), Error> {
        if frame.size.width < 192
            || frame.size.height < 80
            || frame.pixels.len() != frame.size.pixel_count()?
        {
            return Err(Error::InvalidSize);
        }
        let stride = frame.size.width;
        let [r, g, b] = self.theme.background;
        frame.pixels.fill([r, g, b, 255]);
        text(
            frame.pixels,
            stride,
            12,
            12,
            Message::WindowTitle.text(self.locale),
            self.theme.bright,
        );
        for (i, (_, name)) in BUTTONS.iter().enumerate() {
            let x = 12 + i * 84;
            let [r, g, b] = if i == self.focus {
                self.theme.cyan
            } else {
                self.theme.dim
            };
            for y in 40..68 {
                let row = &mut frame.pixels[y * stride + x..y * stride + x + 76];
                if y == 40 || y == 67 {
                    row.fill([r, g, b, 255]);
                } else {
                    row[0] = [r, g, b, 255];
                    row[75] = [r, g, b, 255];
                }
            }
            text(
                frame.pixels,
                stride,
                x + 4,
                46,
                name.text(self.locale),
                self.theme.normal,
            );
        }
        Ok(())
    }
}

fn text(pixels: &mut [[u8; 4]], stride: usize, x: usize, y: usize, label: &str, color: [u8; 3]) {
    let mut x = x;
    let height = pixels.len() / stride;
    for ch in label.chars() {
        let Some(glyph) = get_raster(ch, FontWeight::Regular, RasterHeight::Size16) else {
            continue;
        };
        if glyph.width() > stride - x {
            break;
        }
        for (dy, row) in glyph.rows().take(height - y).enumerate() {
            for (dx, &alpha) in row.iter().enumerate() {
                let pixel = &mut pixels[(y + dy) * stride + x + dx];
                for channel in 0..3 {
                    let foreground = u16::from(color[channel]) * u16::from(alpha);
                    let background = u16::from(pixel[channel]) * u16::from(255 - alpha);
                    pixel[channel] = ((foreground + background + 127) / 255) as u8;
                }
            }
        }
        x += glyph.width();
    }
}

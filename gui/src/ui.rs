// SPDX-License-Identifier: MIT OR Apache-2.0

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

use crate::{Damage, Error, Event, Frame, FrameId, Surface, WakeOn};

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
            background: crate::night::NIGHT.background,
            normal: crate::night::NIGHT.text,
            bright: crate::night::NIGHT.text_bright,
            dim: crate::night::NIGHT.text_dim,
            green: crate::night::NIGHT.ok,
            cyan: crate::night::NIGHT.accent,
            yellow: crate::night::NIGHT.warning,
            red: crate::night::NIGHT.error,
        }
    }
}

/// One window with two keyboard-focusable buttons.
pub struct Demo {
    locale: Locale,
    theme: Theme,
    focus: usize,
    pressed: Option<usize>,
    dirty: bool,
    connected: bool,
    draw_requested: bool,
    waiting: Option<WakeOn>,
    generation: u64,
    latest_submission: Option<FrameId>,
}

const BUTTONS: [(Action, Message); 2] = [
    (Action::Accept, Message::Accept),
    (Action::Cancel, Message::Cancel),
];

const BUTTON_TOP: usize = 40;
const BUTTON_HEIGHT: usize = 28;
const BUTTON_WIDTH: usize = 76;

fn button_left(index: usize) -> usize {
    12 + index * 84
}

fn button_at(x: usize, y: usize) -> Option<usize> {
    if !(BUTTON_TOP..BUTTON_TOP + BUTTON_HEIGHT).contains(&y) {
        return None;
    }
    (0..BUTTONS.len()).find(|&index| {
        let left = button_left(index);
        (left..left + BUTTON_WIDTH).contains(&x)
    })
}

impl Demo {
    pub fn new(locale: Locale, theme: Theme) -> Self {
        Self {
            locale,
            theme,
            focus: 0,
            pressed: None,
            dirty: true,
            connected: true,
            draw_requested: false,
            waiting: None,
            generation: 0,
            latest_submission: None,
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
        self.cancel_pointer();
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

    /// Set keyboard focus and begin a click on the button under the pointer.
    pub fn pointer_down(&mut self, x: usize, y: usize) {
        self.cancel_pointer();
        if let Some(index) = button_at(x, y) {
            self.focus = index;
            self.pressed = Some(index);
            self.invalidate();
        }
    }

    /// Activate only if the release lands inside the button where the press began.
    pub fn pointer_up(&mut self, x: usize, y: usize) -> Option<Action> {
        let index = self.pressed?;
        self.cancel_pointer();
        (button_at(x, y) == Some(index)).then_some(BUTTONS[index].0)
    }

    /// Clear a pending click when the window loses pointer input.
    pub fn cancel_pointer(&mut self) {
        if self.pressed.take().is_some() {
            self.invalidate();
        }
    }

    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Handle an event from the current surface connection.
    /// Tag events at their source endpoint. Generation zero is the first
    /// connection. The replacement connection uses a strictly higher generation.
    pub fn surface_event(&mut self, generation: u64, event: Event) {
        if event == Event::Connected {
            if generation > self.generation {
                self.lose_surface();
                self.generation = generation;
                self.connected = true;
            }
            return;
        }
        if generation != self.generation || !self.connected {
            return;
        }
        match event {
            Event::DrawNext if self.connected => self.draw_requested = true,
            Event::Hidden => {
                self.draw_requested = false;
                self.cancel_pointer();
            }
            Event::Released(_) if self.waiting == Some(WakeOn::SurfaceRelease) => {
                self.waiting = None
            }
            Event::ClientBudgetAvailable if self.waiting == Some(WakeOn::ClientBudget) => {
                self.waiting = None
            }
            Event::Discarded(id) if self.latest_submission == Some(id) => {
                self.latest_submission = None;
                self.invalidate();
            }
            Event::Presented { id, .. } if self.latest_submission == Some(id) => {
                self.latest_submission = None;
            }
            Event::PeerDead | Event::SurfaceClosed => self.lose_surface(),
            _ => {}
        }
    }

    fn lose_surface(&mut self) {
        self.connected = false;
        self.draw_requested = false;
        self.waiting = None;
        self.latest_submission = None;
        self.cancel_pointer();
        self.invalidate();
    }

    /// Drive drawing from backend events. Busy or disconnected surfaces stay idle.
    pub fn draw_scheduled(&mut self, surface: &mut impl Surface) -> Result<Option<FrameId>, Error> {
        if !self.draw_requested || self.waiting.is_some() {
            return Ok(None);
        }

        match self.draw(surface) {
            Ok(Some(id)) => {
                self.draw_requested = false;
                self.latest_submission = Some(id);
                Ok(Some(id))
            }
            Err(Error::WouldBlock(wake)) => {
                self.waiting = Some(wake);
                Ok(None)
            }
            Err(Error::PeerDead) => {
                self.lose_surface();
                Ok(None)
            }
            result => result,
        }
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
            let x = button_left(i);
            let [r, g, b] = if self.pressed == Some(i) {
                self.theme.bright
            } else if i == self.focus {
                self.theme.cyan
            } else {
                self.theme.dim
            };
            for y in BUTTON_TOP..BUTTON_TOP + BUTTON_HEIGHT {
                let row = &mut frame.pixels[y * stride + x..y * stride + x + BUTTON_WIDTH];
                if y == BUTTON_TOP || y == BUTTON_TOP + BUTTON_HEIGHT - 1 {
                    row.fill([r, g, b, 255]);
                } else {
                    row[0] = [r, g, b, 255];
                    row[BUTTON_WIDTH - 1] = [r, g, b, 255];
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

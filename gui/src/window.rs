// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::Event;

pub const MAX_TITLE_BYTES: usize = 128;

/// Localized UTF-8 title with the toolkit's byte limit applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowTitle<'a>(&'a str);

impl<'a> WindowTitle<'a> {
    pub fn new(title: &'a str) -> Self {
        Self(&title[..title.floor_char_boundary(MAX_TITLE_BYTES)])
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseDecision {
    Close,
    KeepOpen,
    Pending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowState {
    Normal,
    Maximized,
    Fullscreen,
    Tiled,
    /// The desktop itself, below all windows: see-through where nothing is drawn.
    Desktop,
}

/// Window commands are separate from buffer ownership and drawing.
pub trait WindowControl {
    type Error;

    fn answer_close(
        &mut self,
        serial: u64,
        decision: CloseDecision,
    ) -> Result<Option<Event>, Self::Error>;

    fn set_title(&mut self, title: &str) -> Result<(), Self::Error> {
        self.apply_title(WindowTitle::new(title))
    }

    fn apply_title(&mut self, title: WindowTitle<'_>) -> Result<(), Self::Error>;
}

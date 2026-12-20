// SPDX-License-Identifier: MIT OR Apache-2.0
//! Colour roles (ADR-0028 section 5). Apps name roles, never colour values;
//! the theme the user picked decides the values.

/// A colour role of the current theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Role {
    Background,
    Surface,
    SurfaceRaised,
    Text,
    TextBright,
    TextDim,
    Accent,
    Ok,
    Warning,
    Error,
}

pub use crate::night::Palette;

impl Palette {
    /// Toren Night, the default theme (ADR-0016 colours).
    pub const NIGHT: Self = crate::night::NIGHT;

    pub fn color(&self, role: Role) -> [u8; 3] {
        match role {
            Role::Background => self.background,
            Role::Surface => self.surface,
            Role::SurfaceRaised => self.surface_raised,
            Role::Text => self.text,
            Role::TextBright => self.text_bright,
            Role::TextDim => self.text_dim,
            Role::Accent => self.accent,
            Role::Ok => self.ok,
            Role::Warning => self.warning,
            Role::Error => self.error,
        }
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::NIGHT
    }
}

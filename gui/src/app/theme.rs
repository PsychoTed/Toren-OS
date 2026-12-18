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

/// The values of every role, as RGB. The Toren backend fills it from the
/// settings service's theme record; the same roles as `toren-settings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: [u8; 3],
    pub surface: [u8; 3],
    pub surface_raised: [u8; 3],
    pub text: [u8; 3],
    pub text_bright: [u8; 3],
    pub text_dim: [u8; 3],
    pub accent: [u8; 3],
    pub ok: [u8; 3],
    pub warning: [u8; 3],
    pub error: [u8; 3],
}

impl Palette {
    /// Toren Night, the default theme (ADR-0016 colours).
    pub const NIGHT: Self = Self {
        background: [0x10, 0x14, 0x1c],
        surface: [0x1c, 0x24, 0x30],
        surface_raised: [0x30, 0x42, 0x58],
        text: [0xc8, 0xcc, 0xd4],
        text_bright: [0xff, 0xff, 0xff],
        text_dim: [0x6b, 0x72, 0x80],
        accent: [0x56, 0xc8, 0xe8],
        ok: [0x5f, 0xd3, 0x8d],
        warning: [0xf2, 0xc1, 0x4e],
        error: [0xff, 0x6b, 0x6b],
    };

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

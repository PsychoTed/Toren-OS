// SPDX-License-Identifier: MIT OR Apache-2.0
/// The colour roles of a theme (ADR-0028 section 5), as RGB.
///
/// The compositor and the terminal take every themable colour from here.
/// Trusted surfaces (secure attention view, trust border, unlock prompt)
/// never use the selected palette.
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

pub(crate) const fn rgb(value: u32) -> [u8; 3] {
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

/// Toren Night, the default. Text roles are ADR-0016's console colours;
/// `surface_raised` is the focused title bar and active dock entry that
/// the desktop has used since 0.5.
pub const NIGHT: Palette = Palette {
    background: rgb(0x10141C),
    surface: rgb(0x1C2430),
    surface_raised: rgb(0x304258),
    text: rgb(0xC8CCD4),
    text_bright: rgb(0xFFFFFF),
    text_dim: rgb(0x6B7280),
    accent: rgb(0x56C8E8),
    ok: rgb(0x5FD38D),
    warning: rgb(0xF2C14E),
    error: rgb(0xFF6B6B),
};

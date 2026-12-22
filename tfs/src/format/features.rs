// SPDX-License-Identifier: MIT OR Apache-2.0
//! Funktionsflaggor i tre klasser, som i ext4.
//!
//! - **compat**: äldre kod kan läsa och skriva poolen utan att känna till funktionen.
//! - **ro_compat**: äldre kod kan läsa men får inte skriva.
//! - **incompat**: äldre kod får inte montera alls.
//!
//! Format v0 definierar inga funktioner än: alla kända mängder är tomma. Kryptering, komprimering
//! och liknande läggs till som funktionsbitar när de byggs, så att en äldre läsare vägrar i stället
//! för att missförstå disken.

use super::error::FormatError;

/// Kända compat-funktioner i den här versionen av koden.
pub const KNOWN_COMPAT: u64 = 0;
/// Kända ro_compat-funktioner i den här versionen av koden.
pub const KNOWN_RO_COMPAT: u64 = 0;
/// Incompat feature: the pool's blocks are encrypted (format v0.10). Code that does not know
/// it must not mount the pool; code that does needs the keys.
pub const INCOMPAT_ENCRYPTION: u64 = 1 << 0;
/// Incompat feature: some inode is a symbolic link or has permission bits. Set by
/// the first transaction that writes one, so a pool without them still mounts in older code.
pub const INCOMPAT_FILE_ATTRS: u64 = 1 << 1;
/// Kända incompat-funktioner i den här versionen av koden.
pub const KNOWN_INCOMPAT: u64 = INCOMPAT_ENCRYPTION | INCOMPAT_FILE_ATTRS;

/// Funktionsflaggorna i ett överblock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// Kompatibla funktioner.
    pub compat: u64,
    /// Skrivskyddat kompatibla funktioner.
    pub ro_compat: u64,
    /// Inkompatibla funktioner.
    pub incompat: u64,
}

/// Hur poolen får monteras av den här koden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountMode {
    /// Läsa och skriva.
    ReadWrite,
    /// Bara läsa: poolen har ro_compat-funktioner som koden inte känner till.
    ReadOnly,
}

impl Features {
    /// Avgör om koden får montera poolen, och hur. Okända incompat-bitar ger fel, okända
    /// ro_compat-bitar ger skrivskydd, okända compat-bitar ignoreras.
    pub fn mount_mode(&self) -> Result<MountMode, FormatError> {
        let unknown_incompat = self.incompat & !KNOWN_INCOMPAT;
        if unknown_incompat != 0 {
            return Err(FormatError::UnsupportedFeatures {
                incompat: unknown_incompat,
            });
        }
        if self.ro_compat & !KNOWN_RO_COMPAT != 0 {
            return Ok(MountMode::ReadOnly);
        }
        Ok(MountMode::ReadWrite)
    }
}

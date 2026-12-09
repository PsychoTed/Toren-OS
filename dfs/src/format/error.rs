// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fel vid avkodning och validering av diskstrukturer.

use core::fmt;

/// Varför en diskstruktur inte godtogs. Felen är så precisa att en reparation eller ett
/// felmeddelande kan säga exakt vad som är fel, men innehåller aldrig data från disken utöver
/// positioner och fältvärden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    /// Fel magiskt värde: blocket är inte en struktur av den förväntade sorten.
    BadMagic,
    /// Checksumman stämmer inte: blocket är skadat.
    BadChecksum,
    /// Formatversion som den här koden inte kan läsa.
    UnsupportedVersion {
        /// Huvudversion på disken.
        major: u16,
        /// Underversion på disken.
        minor: u16,
    },
    /// Ett reserverat fält är inte noll. `offset` räknas från strukturens början.
    ReservedNotZero {
        /// Första byte som inte är noll.
        offset: usize,
    },
    /// Okänt eller ännu inte implementerat algoritm-ID.
    UnknownAlgorithm {
        /// Fältets namn i specifikationen.
        field: &'static str,
        /// Värdet på disken.
        value: u8,
    },
    /// Ett fält har ett otillåtet värde eller strider mot ett annat fält.
    InvalidField {
        /// Fältets namn i specifikationen.
        field: &'static str,
    },
    /// Poolen använder inkompatibla funktioner som den här koden inte känner till.
    UnsupportedFeatures {
        /// De okända bitarna i `features_incompat`.
        incompat: u64,
    },
    /// Enheten är för liten för formatets fasta områden plus minsta dataområde.
    DeviceTooSmall {
        /// Enhetens storlek i block.
        blocks: u64,
        /// Minsta tillåtna storlek i block.
        min: u64,
    },
    /// Etikettens geometri stämmer inte med den som formatet ger för enhetens storlek.
    GeometryMismatch {
        /// Fältets namn i specifikationen.
        field: &'static str,
    },
    /// Ett överblock låg på fel plats i ringen (`txg` mod antal platser ≠ platsens index).
    WrongSlot {
        /// Platsen överblocket lästes från.
        slot: u32,
        /// Transaktionen i överblocket.
        txg: u64,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::BadMagic => f.write_str("bad magic"),
            Self::BadChecksum => f.write_str("checksum mismatch"),
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported format version {major}.{minor}")
            }
            Self::ReservedNotZero { offset } => {
                write!(f, "reserved byte at offset {offset} is not zero")
            }
            Self::UnknownAlgorithm { field, value } => {
                write!(f, "unknown or unsupported algorithm {value} in {field}")
            }
            Self::InvalidField { field } => write!(f, "invalid value in {field}"),
            Self::UnsupportedFeatures { incompat } => {
                write!(f, "unsupported incompatible features {incompat:#x}")
            }
            Self::DeviceTooSmall { blocks, min } => {
                write!(f, "device has {blocks} blocks, at least {min} needed")
            }
            Self::GeometryMismatch { field } => write!(f, "label geometry mismatch in {field}"),
            Self::WrongSlot { slot, txg } => {
                write!(f, "uberblock for txg {txg} found in wrong ring slot {slot}")
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for FormatError {}

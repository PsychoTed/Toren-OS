//! Arkitekturlagret.
//!
//! Allt som skiljer mellan processorarkitekturer bor här bakom samma
//! uppsättning funktioner. Resten av kärnan (konsol, skal, ...) vet inte
//! vilken CPU den kör på. Varje arkitektur måste exportera:
//!
//! - `NAME`                     arkitekturens namn
//! - `init()`                   tidig init (seriell port, avbrottstabell, ...)
//! - `serial_write(u8)`         skriv en byte till seriekonsolen
//! - `poll_input() -> Option<Key>`  läs tangentbord/seriell port utan att blockera
//! - `cpu_relax()`              vänta lite (spin-hint)
//! - `halt() -> !`              stoppa CPU:n för gott
//! - `reboot() -> !`, `poweroff() -> !`
//! - `rtc() -> Option<DateTime>`  realtidsklockan
//! - `cpu_model(&mut [u8; 48]) -> &str`
//! - `set_keymap(Keymap)`, `keymap() -> Keymap`
//! - `trigger_exception()`      för kommandot `crash`

#[cfg(target_arch = "x86_64")]
mod x86_64;
#[cfg(target_arch = "x86_64")]
pub use self::x86_64::*;

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "aarch64")]
pub use self::aarch64::*;

/// En tangenttryckning, oberoende av om den kom från PS/2 eller seriell port.
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    CtrlC,
    CtrlL,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keymap {
    Se,
    Us,
}

impl Keymap {
    pub const ALL: &[Keymap] = &[Keymap::Se, Keymap::Us];

    /// Koder enligt landsnamn (som DOS `keyb` och Linux `loadkeys`), inte språk:
    /// layout och språk är olika inställningar.
    pub fn code(self) -> &'static str {
        match self {
            Keymap::Se => "se",
            Keymap::Us => "us",
        }
    }

    pub fn from_code(code: &str) -> Option<Keymap> {
        Keymap::ALL.iter().copied().find(|k| k.code().eq_ignore_ascii_case(code))
    }

    pub fn name(self) -> crate::i18n::Msg {
        match self {
            Keymap::Se => crate::i18n::Msg::KeymapSe,
            Keymap::Us => crate::i18n::Msg::KeymapUs,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

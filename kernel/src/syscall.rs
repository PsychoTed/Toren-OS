//! Systemanrop: arkitekturoberoende fördelning (docs/ABI.md).
//!
//! Anropas av arkitekturens ingång (`arch::user`) med avbrott påslagna.
//! Returnerar (status, värde): status 0 = ok, annars en stabil felkod.
//!
//! 0.4 steg 2 har bara det som behövs för att köra och avsluta ett program
//! (`abi_version`, `exit`, `yield`). Resten av ABI v0 (debug_write, minne,
//! trådar, tid) och kontrollerade användarpekare kommer i nästa steg.

/// ABI-versionen (major, minor). Major 0: inget stabilitetslöfte före 1.0.
pub const ABI_MAJOR: u64 = 0;
pub const ABI_MINOR: u64 = 1;

/// Felkoder (docs/ABI.md). Nummer ändras aldrig.
pub const OK: u64 = 0;
pub const NOT_SUPPORTED: u64 = 9;

/// Anropsnummer (docs/ABI.md). Ett nummer byter aldrig betydelse.
pub const SYS_ABI_VERSION: u64 = 0;
pub const SYS_EXIT: u64 = 1;
pub const SYS_YIELD: u64 = 2;

pub fn dispatch(nr: u64, args: [u64; 6]) -> (u64, u64) {
    match nr {
        SYS_ABI_VERSION => (OK, (ABI_MAJOR << 32) | ABI_MINOR),
        SYS_EXIT => crate::process::exit_current(crate::process::ExitStatus::Exited(args[0] as u32)),
        SYS_YIELD => {
            crate::sched::yield_now();
            (OK, 0)
        }
        _ => (NOT_SUPPORTED, 0),
    }
}

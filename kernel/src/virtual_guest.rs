//! Virtual machines (ADR-0044). What only the tests need is in `tests`, built with the feature `selftest`.

const READ: u64 = 1 << 0;
const WRITE: u64 = 1 << 1;
const EXECUTE: u64 = 1 << 2;
const WRITE_BACK: u64 = 6 << 3;
/// An entry of the third level that is a page of 2 MiB itself, for both makers.
const LARGE: u64 = 1 << 7;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

use x86_vcpu::X86NestedPagingFormat;

const NPT_PRESENT: u64 = 1 << 0;
const NPT_WRITE: u64 = 1 << 1;
const NPT_USER: u64 = 1 << 2;
/// Write-through and cache-disable: entry 3 of the host's PAT, which is uncached.
const NPT_UNCACHED: u64 = 1 << 3 | 1 << 4;

/// The guest's page is writable: its stack is there, and AMD CPUs treat every read of the guest's page
/// tables as a write.
fn table_flags(format: X86NestedPagingFormat, leaf: bool) -> u64 {
    match format {
        X86NestedPagingFormat::Ept => READ | WRITE | EXECUTE | if leaf { WRITE_BACK } else { 0 },
        X86NestedPagingFormat::Npt => NPT_PRESENT | NPT_WRITE | NPT_USER,
    }
}

pub(crate) mod host;
mod lapic;
mod runner;
#[cfg(feature = "selftest")]
pub(crate) mod tests;
pub(crate) mod vm;

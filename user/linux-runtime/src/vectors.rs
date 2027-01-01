//! The program's x87, SSE and AVX registers. The runtime and the library do not use them, so they stay the program's own until they are
//! saved or loaded here.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, _xgetbv};
use core::sync::atomic::{AtomicU64, Ordering};
use toren_linux::ExtendedState;

/// What `fxsave64` writes: x87 and SSE.
const LEGACY: usize = 512;
/// Which parts are there, in the 64 bytes after that.
const PARTS: usize = LEGACY;
/// The header says with this that the parts are packed, which only the system itself may use.
const PACKED: usize = LEGACY + 8;
/// The upper halves of the AVX registers, where the kernel has checked that the processor puts them (`arch::fpu`).
const UPPER: usize = LEGACY + 64;
const SIZE: usize = UPPER + 256;
const MXCSR: usize = 24;

const X87: u64 = 1;
const SSE: u64 = 2;
const AVX: u64 = 4;

/// The registers in the standard form of `XSAVE`.
#[repr(C, align(64))]
pub struct Vectors([u8; SIZE]);

/// The parts that programs can use here.
fn parts() -> u64 {
    // The question goes to the host in a virtual machine, which takes long. 0: not asked yet.
    static KNOWN: AtomicU64 = AtomicU64::new(0);
    let known = KNOWN.load(Ordering::Relaxed);
    if known != 0 {
        return known;
    }
    const OSXSAVE: u32 = 1 << 27;
    let parts = if __cpuid(1).ecx & OSXSAVE != 0 {
        // SAFETY: the processor has the instruction and the system has turned it on.
        unsafe { switched_on() & (X87 | SSE | AVX) }
    } else {
        X87 | SSE
    };
    KNOWN.store(parts, Ordering::Relaxed);
    parts
}

/// # Safety
/// Only where `cpuid` says OSXSAVE.
#[target_feature(enable = "xsave")]
unsafe fn switched_on() -> u64 {
    // SAFETY: as the caller has checked.
    unsafe { _xgetbv(0) }
}

impl Vectors {
    pub const EMPTY: Vectors = Vectors([0; SIZE]);

    /// Keep the current thread's registers here.
    pub fn save(&mut self) {
        let parts = parts();
        if parts & AVX != 0 {
            // `xsave64` leaves most of the header as it is.
            self.0[LEGACY..UPPER].fill(0);
            // SAFETY: the area has the size and the alignment that these parts want, and the system has turned the instruction on.
            unsafe {
                asm!("xsave64 [{}]", in(reg) &raw mut *self, in("eax") parts as u32, in("edx") 0, options(nostack))
            };
        } else {
            // SAFETY: the area has the size and the alignment that the instruction wants.
            unsafe { asm!("fxsave64 [{}]", in(reg) &raw mut *self, options(nostack)) };
            self.0[PARTS..UPPER].fill(0);
            self.0[PARTS] = parts as u8;
        }
    }

    /// Give the current thread the registers that [`Vectors::save`] kept.
    pub fn load(&self) {
        let parts = parts();
        if parts & AVX != 0 {
            // SAFETY: the area is from `save` or `checked`, so the processor takes it. The runtime does not use these registers.
            unsafe {
                asm!("xrstor64 [{}]", in(reg) &raw const *self, in("eax") parts as u32, in("edx") 0, options(nostack))
            };
        } else {
            // SAFETY: as above.
            unsafe { asm!("fxrstor64 [{}]", in(reg) &raw const *self, options(nostack)) };
        }
    }

    /// The registers that the program left in `bytes`, or what a program starts with if that is empty. `None`: the processor would
    /// refuse them.
    pub fn checked(bytes: &[u8]) -> Option<Vectors> {
        Self::checked_for(parts(), bytes)
    }

    fn checked_for(known: u64, bytes: &[u8]) -> Option<Vectors> {
        let mut area = Self::EMPTY;
        if bytes.is_empty() {
            area.0[MXCSR..MXCSR + 4].copy_from_slice(&0x1f80_u32.to_le_bytes());
        } else {
            if bytes.len() != size(known) {
                return None;
            }
            area.0[..bytes.len()].copy_from_slice(bytes);
        }
        let word = |at: usize| {
            area.0[at..]
                .first_chunk()
                .copied()
                .map_or(0, u64::from_le_bytes)
        };
        let (parts, mxcsr) = (word(PARTS), word(MXCSR) as u32);
        // Unknown parts, the packed form, or more that only the processor may use.
        if parts & !known != 0 || word(PACKED) != 0 || word(PACKED + 8) != 0 {
            return None;
        }
        // What `xrstor64` does by itself with parts that are not there, `fxrstor64` does not.
        if parts & X87 == 0 {
            area.0[..MXCSR].fill(0);
            area.0[32..160].fill(0);
            area.0[..2].copy_from_slice(&0x37f_u16.to_le_bytes());
        }
        if parts & SSE == 0 {
            area.0[160..LEGACY].fill(0);
            if known & AVX == 0 {
                area.0[MXCSR..MXCSR + 4].copy_from_slice(&0x1f80_u32.to_le_bytes());
                return Some(area);
            }
        }
        // The processor refuses these bits.
        (mxcsr & !0xffff == 0).then_some(area)
    }

    /// For the library.
    pub fn state() -> ExtendedState {
        let mut area = Self::EMPTY;
        area.save();
        let features = parts();
        ExtendedState {
            features,
            bytes: area.0[..size(features)].into(),
        }
    }
}

fn size(parts: u64) -> usize {
    if parts & AVX != 0 { SIZE } else { UPPER }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: u64 = X87 | SSE;
    const ALL: u64 = BOTH | AVX;

    fn with(known: u64, change: impl Fn(&mut [u8])) -> Option<Vectors> {
        let mut bytes = alloc::vec![0xAB; size(known)];
        // Then MXCSR_MASK, which nobody reads.
        bytes[MXCSR..MXCSR + 8].copy_from_slice(&0x1fa0_u64.to_le_bytes());
        bytes[PARTS..UPPER].fill(0);
        bytes[PARTS] = known as u8;
        change(&mut bytes);
        Vectors::checked_for(known, &bytes)
    }

    #[test]
    fn only_what_the_processor_takes() {
        for known in [BOTH, ALL] {
            assert!(with(known, |_| {}).is_some());
            // A part that the system has not turned on, the packed form, reserved bytes, reserved bits of MXCSR.
            assert!(with(known, |bytes| bytes[PARTS] |= 8).is_none());
            assert!(with(known, |bytes| bytes[PARTS + 7] = 0x80).is_none());
            assert!(with(known, |bytes| bytes[PACKED + 7] = 0x80).is_none());
            assert!(with(known, |bytes| bytes[PACKED + 8] = 1).is_none());
            assert!(with(known, |bytes| bytes[MXCSR + 2] = 1).is_none());
            assert!(Vectors::checked_for(known, &[0; 512]).is_none());
        }
        assert!(with(BOTH, |bytes| bytes[PARTS] = ALL as u8).is_none());
        // XRSTOR looks at MXCSR also where the header names no part.
        assert!(with(ALL, |bytes| (bytes[PARTS], bytes[MXCSR + 2]) = (0, 1)).is_none());
    }

    #[test]
    fn parts_that_are_not_there_have_their_first_values() {
        for known in [BOTH, ALL] {
            let fresh = Vectors::checked_for(known, &[]).unwrap();
            let none = with(known, |bytes| {
                bytes[PARTS] = 0;
                bytes[MXCSR..MXCSR + 4].copy_from_slice(&0x1f80_u32.to_le_bytes());
            });
            assert!(none.unwrap().0[..LEGACY] == fresh.0[..LEGACY]);
        }
    }

    #[test]
    fn what_is_saved_can_be_loaded() {
        let state = Vectors::state();
        assert_eq!(state.bytes.len(), size(state.features));
        Vectors::checked(&state.bytes).unwrap().load();
        assert_eq!(Vectors::state().bytes[..2], state.bytes[..2]);
    }
}

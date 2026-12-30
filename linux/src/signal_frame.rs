// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a signal handler finds on the stack, and where `rt_sigreturn` finds the way back: the
//! structures of `<sys/ucontext.h>` and `<signal.h>` for x86-64.
//!
//! From the stack pointer up: the return address, `struct ucontext`, `struct siginfo`, and higher
//! up the extended state (`struct _fpstate`), which `ucontext` points to.

use crate::layout::{bytes, u32_at, u64_at, words};
use crate::signals::{Detail, Info};
use crate::{ExtendedState, Registers};
use alloc::vec::Vec;

const CONTEXT: usize = 304;
const INFO: usize = 128;
/// The return address, both structures.
const FRAME: u64 = (8 + CONTEXT + INFO) as u64;
/// Below the stack pointer, the function that was running may use this much (System V ABI).
pub const RED_ZONE: u64 = 128;

/// `uc_flags`: the extended state is in XSAVE format, `ss` is saved, and is to be restored.
const CONTEXT_FLAGS: u64 = 1 | 2 | 4;
/// The segments of 64-bit code and of its stack, and that of 32-bit code, as Linux numbers them.
const CODE_64: u64 = 0x33;
const CODE_32: u64 = 0x23;
const DATA: u64 = 0x2B;
/// The one with a base (`set_thread_area`), which 32-bit code may have its stack in too.
const DATA_32: u64 = 0x63;

/// In the extended state, the bytes that XSAVE leaves to software (`struct _fpx_sw_bytes`).
const SOFTWARE: usize = 464;
const LEGACY: usize = 512;
const XSAVE_HEADER: usize = 64;
const MAGIC_START: u32 = 0x4650_5853;
const MAGIC_END: u32 = 0x4650_5845;

/// Carry, parity, adjust, zero, sign, trap, direction, overflow, resume and alignment check: what
/// a program may choose. The others belong to the system.
const FREE_FLAGS: u64 = 0x5_0DD5;
/// Off when a handler starts: trap, direction, resume.
const HANDLER_FLAGS_OFF: u64 = 0x1_0500;

/// What the program did when it was interrupted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context {
    pub registers: Registers,
    pub mask: u64,
    pub alt_stack: [u64; 3],
    /// Trap number, error code and address of the last fault.
    pub trap: [u64; 3],
}

/// Where the parts of a new frame go.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// `rsp` when the handler starts.
    pub stack: u64,
    pub context: u64,
    pub info: u64,
    pub extended: u64,
}

/// The most room a frame takes, with what is lost to alignment.
pub fn size(extended: &ExtendedState) -> u64 {
    (extended.bytes.len() as u64).saturating_add(4 + 63 + FRAME + 15 + 8)
}

/// Find room for a frame below `top`. `None` below address 0.
pub fn place(top: u64, extended: &ExtendedState) -> Option<Place> {
    let size = (extended.bytes.len() as u64).checked_add(4)?;
    let extended = top.checked_sub(size)? & !63;
    // As after a `call`: a multiple of 16 before the return address was pushed.
    let stack = (extended.checked_sub(FRAME)? & !15).checked_sub(8)?;
    let context = stack.checked_add(8)?;
    Some(Place {
        stack,
        context,
        info: context.checked_add(CONTEXT as u64)?,
        extended,
    })
}

/// The bytes from `place.stack`.
pub fn build(place: Place, restorer: u64, c: &Context, info: &Info) -> Vec<u8> {
    let r = &c.registers;
    let [address, flags, size] = c.alt_stack;
    let [trap, error, fault_address] = c.trap;
    let (code, data) = match r.segments {
        0 => (CODE_64, DATA),
        segments => (segments & 0xFFFF, segments >> 16 & 0xFFFF),
    };
    let mut out = Vec::new();
    out.extend_from_slice(&bytes::<39, 312>([
        restorer,
        CONTEXT_FLAGS,
        0,
        address,
        flags,
        size,
        r.r8,
        r.r9,
        r.r10,
        r.r11,
        r.r12,
        r.r13,
        r.r14,
        r.r15,
        r.rdi,
        r.rsi,
        r.rbp,
        r.rbx,
        r.rdx,
        r.rax,
        r.rcx,
        r.rsp,
        r.rip,
        r.rflags,
        code | data << 48,
        error,
        trap,
        c.mask,
        fault_address,
        place.extended,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        c.mask,
    ]));
    out.extend_from_slice(&info_bytes(info));
    out
}

/// `struct siginfo`.
pub fn info_bytes(info: &Info) -> [u8; INFO] {
    let mut words = [0; INFO / 8];
    let mut error = 0;
    let detail = match info.detail {
        Detail::None => 0,
        Detail::Sender { pid, user } => u64::from(pid) | u64::from(user) << 32,
        Detail::Address(address) => address,
        Detail::Child { pid, user, status } => {
            words[3] = (status as u32).into();
            u64::from(pid) | u64::from(user) << 32
        }
        Detail::Call {
            address,
            number,
            architecture,
            data,
        } => {
            words[3] = u64::from(number) | u64::from(architecture) << 32;
            error = data;
            address
        }
    };
    words[0] = u64::from(info.signal) | u64::from(error) << 32;
    words[1] = (info.code as u32).into();
    words[2] = detail;
    bytes(words)
}

/// The registers with which the handler starts.
pub fn handler_registers(place: Place, handler: u64, signal: u32, old: &Registers) -> Registers {
    Registers {
        rdi: signal.into(),
        rsi: place.info,
        rdx: place.context,
        rax: 0,
        rsp: place.stack,
        rip: handler,
        rflags: old.rflags & !HANDLER_FLAGS_OFF,
        segments: 0,
        ..*old
    }
}

pub const CONTEXT_SIZE: usize = CONTEXT;

/// Read `struct ucontext` back. The program may have changed all of it: only flags that a program
/// may choose are taken, and only segments that one can have. Also the address of the extended state.
pub fn parse(raw: &[u8], now: &Registers) -> Option<(Context, u64)> {
    let [_, _, address, flags, size, rest @ ..] = words::<38>(raw)?;
    let [r8, r9, r10, r11, r12, r13, r14, r15, rest @ ..] = rest;
    let [
        rdi,
        rsi,
        rbp,
        rbx,
        rdx,
        rax,
        rcx,
        rsp,
        rip,
        rflags,
        rest @ ..,
    ] = rest;
    let [segments, error, trap, _, fault_address, extended, .., mask] = rest;
    // What is between the two, FS and GS, has no meaning any more on Linux either.
    let segments = match (segments & 0xFFFF, segments >> 48) {
        (CODE_64, _) => 0,
        (CODE_32, data @ (DATA | DATA_32)) => CODE_32 | data << 16,
        _ => return None,
    };
    let registers = Registers {
        rax,
        rbx,
        rcx,
        rdx,
        rsi,
        rdi,
        rbp,
        rsp,
        r8,
        r9,
        r10,
        r11,
        r12,
        r13,
        r14,
        r15,
        rip,
        rflags: now.rflags & !FREE_FLAGS | rflags & FREE_FLAGS,
        segments,
    };
    let trap = [trap, error, fault_address];
    Some((
        Context {
            registers,
            mask,
            alt_stack: [address, flags, size],
            trap,
        },
        extended,
    ))
}

/// The extended state as it goes on the stack: with its size, so that programs can check it.
pub fn mark(state: &ExtendedState) -> Vec<u8> {
    let size = state.bytes.len() as u32;
    let mut out = state.bytes.clone();
    let [f0, f1, f2, f3, f4, f5, f6, f7] = state.features.to_le_bytes();
    let mut software = [0; LEGACY - SOFTWARE];
    let (head, _) = software.split_at_mut(20);
    let [m0, m1, m2, m3] = MAGIC_START.to_le_bytes();
    let [e0, e1, e2, e3] = size.saturating_add(4).to_le_bytes();
    let [s0, s1, s2, s3] = size.to_le_bytes();
    head.copy_from_slice(&[
        m0, m1, m2, m3, e0, e1, e2, e3, f0, f1, f2, f3, f4, f5, f6, f7, s0, s1, s2, s3,
    ]);
    if let Some(part) = out.get_mut(SOFTWARE..LEGACY) {
        part.copy_from_slice(&software);
    }
    out.extend_from_slice(&MAGIC_END.to_le_bytes());
    out
}

/// The reverse of [`mark`]. `raw` is what is on the stack now, `size` the size of the host's
/// state. A program may also leave only the first 512 bytes, the format from before XSAVE.
pub fn unmark(mut raw: Vec<u8>, size: usize) -> Option<Vec<u8>> {
    if raw.len() < LEGACY {
        return None;
    }
    let whole = u32_at(&raw, SOFTWARE)? == MAGIC_START
        && u64_at(&raw, SOFTWARE.checked_add(16)?)? & u64::from(u32::MAX) == size as u64
        && u32_at(&raw, size) == Some(MAGIC_END);
    raw.truncate(if whole { size } else { LEGACY });
    raw.resize(size, 0);
    raw.get_mut(SOFTWARE..LEGACY)?.fill(0);
    if !whole {
        // Which parts are there: x87 and SSE.
        let (_, header) = raw.split_at_checked(LEGACY)?;
        debug_assert!(header.len() >= XSAVE_HEADER);
        *raw.get_mut(LEGACY)? = 3;
    }
    Some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Where the segments are in `struct ucontext`.
    const SEGMENTS_AT: usize = 184;

    fn context() -> Context {
        let registers = Registers {
            rax: 1,
            rbx: 2,
            rcx: 3,
            rdx: 4,
            rsi: 5,
            rdi: 6,
            rbp: 7,
            rsp: 8,
            r8: 9,
            r9: 10,
            r10: 11,
            r11: 12,
            r12: 13,
            r13: 14,
            r14: 15,
            r15: 16,
            rip: 17,
            rflags: 0x246,
            segments: 0,
        };
        Context {
            registers,
            mask: 18,
            alt_stack: [19, 1, 20],
            trap: [21, 22, 23],
        }
    }

    #[test]
    fn a_frame_leads_back_to_where_it_came_from() {
        let state = ExtendedState {
            features: 7,
            bytes: vec![9; 832],
        };
        for top in 0x10_0000..0x10_0080 {
            let place = place(top, &state).unwrap();
            assert!(top - place.stack <= size(&state));
            assert_eq!((place.stack % 16, place.extended % 64), (8, 0));
            assert!(place.extended + 836 <= top && place.info + INFO as u64 <= place.extended);
            let info = Info {
                signal: 11,
                code: 1,
                detail: Detail::Address(77),
            };
            let frame = build(place, 99, &context(), &info);
            assert_eq!(frame.len() as u64, FRAME);
            assert_eq!(frame[..8], 99u64.to_le_bytes());
            assert_eq!(
                parse(&frame[8..], &context().registers),
                Some((context(), place.extended))
            );
            let at = (place.info - place.stack) as usize;
            assert_eq!(words(&frame[at..]), Some([11, 1, 77]));
        }
        assert!(place(100, &state).is_none());
    }

    #[test]
    fn a_program_cannot_choose_system_flags() {
        let mut c = context();
        c.registers.rflags = u64::MAX;
        let place = Place {
            stack: 0,
            context: 0,
            info: 0,
            extended: 0,
        };
        let info = Info {
            signal: 1,
            code: 0,
            detail: Detail::None,
        };
        let frame = build(place, 0, &c, &info);
        let (back, _) = parse(&frame[8..], &context().registers).unwrap();
        assert_eq!(back.registers.rflags, 0x246 | FREE_FLAGS);
    }

    #[test]
    fn only_segments_that_a_program_can_have_are_read() {
        let at = |raw: &mut [u8], segments: u64| {
            raw[SEGMENTS_AT..][..8].copy_from_slice(&segments.to_le_bytes());
            parse(raw, &Registers::default()).map(|(context, _)| context.registers.segments)
        };
        let mut raw = [0; CONTEXT];
        for (segments, want) in [
            (0x33 | 0x2B << 48, Some(0)),
            (0x33, Some(0)),
            (0x23 | 0x2B << 48, Some(0x2B_0023)),
            (0x23 | 0x63 << 48, Some(0x63_0023)),
            // What is in the place of FS and GS does not matter.
            (0x23 | 0xFFFF_FFFF << 16 | 0x2B << 48, Some(0x2B_0023)),
            (0x23, None),
            (0x23 | 0x10 << 48, None),
            (0x08 | 0x2B << 48, None),
            (0x10 | 0x2B << 48, None),
            (0, None),
            (u64::MAX, None),
        ] {
            assert_eq!(at(&mut raw, segments), want, "{segments:#x}");
        }
    }

    #[test]
    fn a_frame_of_32_bit_code_leads_back_too() {
        let mut c = context();
        c.registers.segments = 0x63_0023;
        let (place, info) = (
            Place {
                stack: 0,
                context: 0,
                info: 0,
                extended: 0,
            },
            Info {
                signal: 1,
                code: 0,
                detail: Detail::None,
            },
        );
        let frame = build(place, 0, &c, &info);
        let (back, _) = parse(&frame[8..], &Registers::default()).unwrap();
        assert_eq!(back.registers.segments, 0x63_0023);
        assert_eq!(handler_registers(place, 1, 1, &c.registers).segments, 0);
    }

    proptest! {
        #[test]
        fn whatever_a_program_leaves_on_its_stack_is_read(
            mut raw in prop::collection::vec(any::<u8>(), 0..900),
            magic: bool,
            code in prop::sample::select(vec![0x23u8, 0x33, 0]),
        ) {
            if raw.len() > SEGMENTS_AT + 8 {
                raw[SEGMENTS_AT..][..8].copy_from_slice(&[code, 0, 0, 0, 0, 0, 0x2B, 0]);
            }
            if magic && raw.len() > LEGACY {
                raw[SOFTWARE..SOFTWARE + 4].copy_from_slice(&MAGIC_START.to_le_bytes());
            }
            if let Some((context, _)) = parse(&raw, &Registers::default()) {
                prop_assert_eq!(context.registers.rflags & !FREE_FLAGS, 0);
            }
            let state = unmark(raw.clone(), 832);
            prop_assert_eq!(state.is_some(), raw.len() >= LEGACY);
            prop_assert!(state.is_none_or(|state| state.len() == 832));
        }
    }

    #[test]
    fn the_extended_state_survives_or_falls_back() {
        let mut state = ExtendedState {
            features: 7,
            bytes: vec![9; 832],
        };
        state.bytes[SOFTWARE..LEGACY].fill(0);
        let marked = mark(&state);
        assert_eq!(marked.len(), 836);
        assert_eq!(unmark(marked.clone(), 832), Some(state.bytes.clone()));
        let mut broken = marked;
        broken[832] = 0;
        let legacy = unmark(broken, 832).unwrap();
        assert_eq!(legacy[..LEGACY], state.bytes[..LEGACY]);
        assert_eq!(
            (legacy[LEGACY], legacy[LEGACY + 1..].iter().max()),
            (3, Some(&0))
        );
        assert_eq!(unmark(vec![0; 100], 832), None);
    }
}

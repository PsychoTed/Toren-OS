// SPDX-License-Identifier: MIT OR Apache-2.0

//! What Linux makes of the processor's exceptions, for a host that gets those and not signals.

use crate::signal_calls::Fault;
use crate::{Errno, Host, Outcome, Process, Registers};
use linux_raw_sys::general as raw;

/// The end of the addresses that programs can have.
const USER_END: u64 = 1 << 47;
/// The error code of `int3` when programs may not use the interrupt: the number, and that it is one.
const BREAKPOINT: u32 = 3 << 3 | 2;
/// The error code of `int 0x80`, and its size.
const SYSTEM_CALL_32: u32 = 0x80 << 3 | 2;
const SYSTEM_CALL_32_SIZE: u64 = 2;
/// `set_thread_area` in 32-bit Linux; `linux-raw-sys` has the numbers of 64-bit Linux.
const SET_THREAD_AREA_32: u32 = 243;
/// Added to the number of such a system call in the list of those that are missing.
const NUMBERS_32: u32 = 1_000_000;
/// The one-byte form of `int3`.
const BREAKPOINT_SIZE: u64 = 1;

/// An exception in the program, as the processor describes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Exception {
    pub number: u32,
    pub error: u32,
    /// For a page fault: the address that the program wanted.
    pub address: u64,
}

impl Process {
    /// The processor stopped a thread of the program with `exception`. The same as
    /// [`Process::fault`], for a host that does not know the signal.
    pub fn exception(
        &mut self,
        host: &mut impl Host,
        thread: u32,
        registers: &mut Registers,
        exception: Exception,
    ) -> Outcome {
        if (exception.number, exception.error) == (13, SYSTEM_CALL_32) {
            return self.system_call_32(host, thread, registers);
        }
        let fault = match self.to_fault(host, registers, exception) {
            Ok(fault) => fault,
            Err(_) => return Outcome::Killed(raw::SIGSEGV),
        };
        self.fault(host, thread, registers, fault)
    }

    /// `int 0x80`, with which a program calls 32-bit Linux, also from 64-bit code. Toren runs no 32-bit Linux
    /// programs, but one of its calls is the only way to a segment for 32-bit code.
    fn system_call_32(
        &mut self,
        host: &mut impl Host,
        thread: u32,
        registers: &mut Registers,
    ) -> Outcome {
        if !self.make_current(thread) || self.is_stopped(host) {
            return Outcome::Wait;
        }
        registers.rip = registers.rip.saturating_add(SYSTEM_CALL_32_SIZE);
        if let Some(outcome) = self.filter(host, crate::bpf::I386, registers) {
            return self.settle(host, registers, outcome);
        }
        let number = registers.rax as u32;
        let result = if number == SET_THREAD_AREA_32 {
            self.set_thread_area(host, u64::from(registers.rbx as u32))
        } else {
            self.unsupported.insert(number.saturating_add(NUMBERS_32));
            Err(Errno::ENOSYS)
        };
        let outcome = self.finish(host, registers, number, result);
        self.settle(host, registers, outcome)
    }

    fn to_fault(
        &self,
        host: &mut impl Host,
        registers: &mut Registers,
        exception: Exception,
    ) -> Result<Fault, Errno> {
        let Exception {
            number,
            error,
            address,
        } = exception;
        let here = registers.rip;
        // The code for all that Linux has no better word for.
        let kernel = raw::SI_KERNEL as i32;
        let mut trap = (number, error);
        let (signal, code, address) = match number {
            0 => (raw::SIGFPE, raw::FPE_INTDIV as i32, here),
            1 => (raw::SIGTRAP, raw::TRAP_TRACE as i32, here),
            6 => (raw::SIGILL, raw::ILL_ILLOPN as i32, here),
            11 | 12 => (raw::SIGBUS, kernel, 0),
            13 if error == BREAKPOINT => {
                // Afterwards the program goes on behind it.
                registers.rip = here.saturating_add(BREAKPOINT_SIZE);
                trap = (3, 0);
                (raw::SIGTRAP, kernel, 0)
            }
            // Between the two halves there are no addresses. A processor raises number 13 then, but QEMU a
            // page fault.
            14 if (USER_END..USER_END.wrapping_neg()).contains(&address) => {
                trap = (13, 0);
                (raw::SIGSEGV, kernel, 0)
            }
            14 => {
                let code = if self.memory.is_mapped(address) {
                    raw::SEGV_ACCERR
                } else {
                    raw::SEGV_MAPERR
                };
                (raw::SIGSEGV, code as i32, address)
            }
            16 | 19 => {
                let state = host.extended_state()?.bytes;
                (raw::SIGFPE, floating_point(number, &state), here)
            }
            17 => (raw::SIGBUS, raw::BUS_ADRALN as i32, 0),
            _ => (raw::SIGSEGV, kernel, 0),
        };
        Ok(Fault {
            signal,
            code,
            address,
            trap: trap.0,
            error: trap.1,
        })
    }
}

/// Which of the floating point exceptions that the program wants to know of has happened.
fn floating_point(number: u32, state: &[u8]) -> i32 {
    let half = |at: usize| {
        let bytes = state.get(at..).and_then(|rest| rest.first_chunk());
        bytes.map_or(0, |bytes| u16::from_le_bytes(*bytes))
    };
    // In the state that `fxsave` writes: the x87 control and status words, or MXCSR.
    let happened = if number == 16 {
        half(2) & !half(0)
    } else {
        half(24) & !(half(24) >> 7)
    };
    let codes = [
        (1 << 0, raw::FPE_FLTINV),
        (1 << 2, raw::FPE_FLTDIV),
        (1 << 3, raw::FPE_FLTOVF),
        (1 << 1 | 1 << 4, raw::FPE_FLTUND),
        (1 << 5, raw::FPE_FLTRES),
    ];
    let found = codes.iter().find(|(bits, _)| happened & bits != 0);
    found.map_or(0, |(_, code)| *code as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_calls::tests::start;
    use crate::host::testing::TestHost;

    #[test]
    fn exceptions_as_linux_reports_them() {
        let mut host = TestHost::default();
        let mut process = start(&mut host);
        let mapped = process.memory().mappings().next().unwrap().range.start;
        let here = 0x1234;
        for (number, error, address, want) in [
            (0, 0, 0, (raw::SIGFPE, 1, here, 0)),
            (1, 0, 0, (raw::SIGTRAP, 2, here, 1)),
            (6, 0, 0, (raw::SIGILL, 2, here, 6)),
            (12, 0, 0, (raw::SIGBUS, 128, 0, 12)),
            (13, 0, 0, (raw::SIGSEGV, 128, 0, 13)),
            (13, BREAKPOINT, 0, (raw::SIGTRAP, 128, 0, 3)),
            (14, 7, mapped, (raw::SIGSEGV, 2, mapped, 14)),
            (14, 6, 64, (raw::SIGSEGV, 1, 64, 14)),
            (14, 5, u64::MAX, (raw::SIGSEGV, 1, u64::MAX, 14)),
            (14, 5, 1 << 62, (raw::SIGSEGV, 128, 0, 13)),
            (17, 0, 0, (raw::SIGBUS, 1, 0, 17)),
        ] {
            let mut registers = Registers {
                rip: here,
                ..Registers::default()
            };
            let exception = Exception {
                number,
                error,
                address,
            };
            let fault = process
                .to_fault(&mut host, &mut registers, exception)
                .unwrap();
            let got = (fault.signal, fault.code, fault.address, fault.trap);
            assert_eq!(got, want, "{exception:?}");
            assert_eq!(registers.rip - here, u64::from(error == BREAKPOINT));
        }
        // No handler: the program ends.
        let exception = Exception {
            number: 6,
            error: 0,
            address: 0,
        };
        let thread = process.thread();
        let end = process.exception(&mut host, thread, &mut Registers::default(), exception);
        assert_eq!(end, Outcome::Killed(raw::SIGILL));
    }

    #[test]
    fn floating_point_exceptions() {
        let state = |at: usize, value: u16| {
            let mut state = [0u8; 32];
            // Everything masked, but for what a case opens.
            state[0..2].copy_from_slice(&0x37F_u16.to_le_bytes());
            state[at..at + 2].copy_from_slice(&value.to_le_bytes());
            state
        };
        for (value, code) in [(1, 7), (4, 3), (8, 4), (16, 5), (2, 5), (32, 6), (0, 0)] {
            assert_eq!(floating_point(19, &state(24, value)), code);
            // Masked: it happened before, and the program did not want to know.
            assert_eq!(floating_point(19, &state(24, value | 0x1F80)), 0);
            let mut x87 = state(0, 0x340);
            x87[2..4].copy_from_slice(&value.to_le_bytes());
            assert_eq!(floating_point(16, &x87), code);
            assert_eq!(floating_point(16, &state(2, value)), 0);
        }
        assert_eq!(floating_point(16, &[]), 0);
    }
}

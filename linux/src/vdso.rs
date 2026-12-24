// SPDX-License-Identifier: MIT OR Apache-2.0
//! The clock without system calls: what Linux calls the vDSO.
//!
//! Browsers, games and databases read the clock thousands of times a second. On Linux that is no system call: the
//! C library calls a function that the kernel put into the program's memory, and that computes the time from the
//! processor's own counter. Here the functions are in `vdso.s`, and the page before them has the numbers that they need.
//!
//! The monotonic clock needs only numbers that never change. The time since 1970 is the monotonic time plus an offset,
//! which changes when somebody sets the clock. So the functions trust it only for [`FRESH`], and then make the system
//! call, which writes it again ([`Process::real_time`]).

use crate::host::{Clock, Host, HostError, Protection};
use crate::memory::{AddressSpace, PAGE, Place};
use crate::process::Process;

/// The processor's counter, if it goes at the same rate all the time and has the same value on every CPU.
#[derive(Clone, Copy, Debug)]
pub struct ProcessorCounter {
    /// Its value when [`Clock::Monotonic`] was 0.
    pub at_zero: u64,
    /// How much it counts in a second. The host's monotonic clock counts by it.
    pub rate: u64,
}

/// What the library needs to give programs a clock without system calls.
#[derive(Clone, Copy, Debug)]
pub struct FastClock {
    /// `vdso.s`, assembled.
    pub code: &'static [u8],
    pub counter: ProcessorCounter,
}

/// For how long the offset serves, in nanoseconds.
const FRESH: u64 = 1_000_000_000;
/// The longest between two readings of the clock from which an offset is made.
const PAUSE: u64 = 1_000_000;
/// An offset this close to the old one is the same. The real clock would otherwise go back a little at times.
const SAME: u64 = 2_000_000;

/// Where the numbers are in their page, as in `vdso.s`.
const REAL_OFFSET: u64 = 24;
const REAL_UNTIL: u64 = 32;

/// The monotonic clock, computed from the counter.
#[derive(Clone, Copy, Debug)]
pub struct CounterClock {
    at_zero: u64,
    /// `counted * multiplier >> shift` is the time in nanoseconds. As exact as 64 bits allow, so that it agrees with the
    /// host's own division for as long as a machine runs.
    multiplier: u64,
    shift: u32,
}

impl CounterClock {
    /// `None` for a rate that is no rate.
    pub fn new(counter: ProcessorCounter) -> Option<CounterClock> {
        let ProcessorCounter { at_zero, rate } = counter;
        (32..64).rev().find_map(|shift| {
            let wide = 1_000_000_000_u128.checked_shl(shift)?;
            let multiplier = u64::try_from(wide.checked_div(rate.into())?).ok()?;
            Some(CounterClock {
                at_zero,
                multiplier,
                shift,
            })
        })
    }

    /// The time when the counter has this value. The functions in `vdso.s` compute the same.
    pub fn nanoseconds(&self, counter: u64) -> u64 {
        let counted = u128::from(counter.saturating_sub(self.at_zero));
        let time = counted.saturating_mul(self.multiplier.into()) >> self.shift;
        u64::try_from(time).unwrap_or(u64::MAX)
    }
}

/// Put the functions into the program's memory. Returns the address of the file for `AT_SYSINFO_EHDR`, and 0 without a
/// clock that they could use.
pub(crate) fn load(
    host: &mut impl Host,
    memory: &mut AddressSpace,
    clock: Option<FastClock>,
) -> Result<u64, HostError> {
    let Some(FastClock { code, counter }) = clock else {
        return Ok(0);
    };
    let Some(clock) = CounterClock::new(counter) else {
        return Ok(0);
    };
    if code.len() as u64 > PAGE {
        return Ok(0);
    }
    let len = PAGE.saturating_mul(2);
    // Without room for it the program does not start for other reasons.
    let Ok(numbers) = memory.map(host, Place::Any(0), len, Protection::ReadWrite) else {
        return Ok(0);
    };
    let file = numbers.saturating_add(PAGE);
    host.write_memory(file, code)?;
    for (at, number) in [clock.at_zero, clock.multiplier, clock.shift.into()]
        .into_iter()
        .enumerate()
    {
        let at = (at as u64).saturating_mul(8);
        host.write_memory(numbers.saturating_add(at), &number.to_le_bytes())?;
    }
    if memory
        .protect(host, file, PAGE, Protection::ReadExecute)
        .is_err()
    {
        // A host that makes no code. The page stays, and nobody hears of it.
        return Ok(0);
    }
    memory.keep_clock(numbers, len);
    Ok(file)
}

impl Process {
    /// The time since 1970, also for the functions that make no system call.
    pub(crate) fn real_time(&mut self, host: &mut impl Host) -> u64 {
        let Some(numbers) = self.memory.clock() else {
            return host.now(Clock::Real);
        };
        let before = host.now(Clock::Monotonic);
        let real = host.now(Clock::Real);
        let now = host.now(Clock::Monotonic);
        let mut offset = real.saturating_sub(before);
        if now.saturating_sub(before) > PAUSE || real < before {
            return real;
        }
        let at = |field: u64| numbers.saturating_add(field);
        let mut old = [0; 8];
        if host.read_memory(at(REAL_OFFSET), &mut old).is_err() {
            return real;
        }
        let old = u64::from_le_bytes(old);
        if old.abs_diff(offset) < SAME {
            offset = old;
        }
        // Another thread that reads them meanwhile sees that the end has changed. Each write is one store.
        for (field, value) in [
            (REAL_UNTIL, 0),
            (REAL_OFFSET, offset),
            (REAL_UNTIL, now.saturating_add(FRESH)),
        ] {
            if host.write_memory(at(field), &value.to_le_bytes()).is_err() {
                return real;
            }
        }
        now.saturating_add(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agrees_with_a_division() {
        for rate in [
            1_000_000,
            19_200_000,
            999_999_937,
            1_000_000_000,
            2_494_132_811,
            6_000_000_000,
        ] {
            let at_zero = 1000;
            let clock = CounterClock::new(ProcessorCounter { at_zero, rate }).unwrap();
            // Up to ten years.
            for seconds in [0, 1, 60, 86_400, 315_360_000] {
                let counted = u128::from(rate) * seconds + 12_345;
                let Ok(counter) = u64::try_from(counted + 1000) else {
                    continue;
                };
                let exact = counted * 1_000_000_000 / u128::from(rate);
                let ours = u128::from(clock.nanoseconds(counter));
                assert!(exact - ours <= 1, "{rate} {seconds}: {exact} {ours}");
            }
        }
        let none = ProcessorCounter {
            at_zero: 0,
            rate: 0,
        };
        assert!(CounterClock::new(none).is_none());
    }
}

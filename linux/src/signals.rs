// SPDX-License-Identifier: MIT OR Apache-2.0

//! Signal state. A signal with its default action works; running a handler needs the upcall
//! context from the kernel (ADR-0017 requirement 2) and is not supported yet.

use crate::Errno;
use linux_raw_sys::general as raw;

/// The highest signal number.
pub const LAST: u32 = 64;
/// `struct sigaltstack` flag: no alternative stack.
const SS_DISABLE: u64 = raw::SS_DISABLE as u64;
const MIN_STACK: u64 = raw::MINSIGSTKSZ as u64;
const SIG_DFL: u64 = 0;
const SIG_IGN: u64 = 1;

/// `struct kernel_sigaction` as its four words: handler, flags, restorer, mask.
pub type Action = [u64; 4];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Ignored,
    /// Blocked by the mask, delivered when it is unblocked.
    Pending,
    /// The program ends.
    Kill(u32),
}

#[derive(Debug)]
pub struct Signals {
    actions: [Action; LAST as usize],
    mask: u64,
    pending: u64,
    /// Address, flags, size.
    pub alt_stack: [u64; 3],
}

fn bit(signal: u32) -> u64 {
    signal
        .checked_sub(1)
        .and_then(|n| 1u64.checked_shl(n))
        .unwrap_or(0)
}

/// These two can be neither blocked nor handled.
fn unblockable() -> u64 {
    bit(raw::SIGKILL) | bit(raw::SIGSTOP)
}

impl Signals {
    pub fn new() -> Signals {
        Signals {
            actions: [[0; 4]; LAST as usize],
            mask: 0,
            pending: 0,
            alt_stack: [0, SS_DISABLE, 0],
        }
    }

    fn slot(&mut self, signal: u32) -> Result<&mut Action, Errno> {
        let index = signal.checked_sub(1).ok_or(Errno::EINVAL)?;
        self.actions.get_mut(index as usize).ok_or(Errno::EINVAL)
    }

    /// `rt_sigaction`: the old action, after setting the new one if there is one.
    pub fn action(&mut self, signal: u32, new: Option<Action>) -> Result<Action, Errno> {
        if new.is_some() && bit(signal) & unblockable() != 0 {
            return Err(Errno::EINVAL);
        }
        let slot = self.slot(signal)?;
        let old = *slot;
        if let Some([handler, flags, restorer, mask]) = new {
            *slot = [handler, flags, restorer, mask & !unblockable()];
        }
        Ok(old)
    }

    pub fn mask(&self) -> u64 {
        self.mask
    }

    /// `rt_sigprocmask` with a new set. Afterwards [`Signals::next`] may have work.
    pub fn change_mask(&mut self, how: u32, set: u64) -> Result<(), Errno> {
        let mask = match how {
            raw::SIG_BLOCK => self.mask | set,
            raw::SIG_UNBLOCK => self.mask & !set,
            raw::SIG_SETMASK => set,
            _ => return Err(Errno::EINVAL),
        };
        self.mask = mask & !unblockable();
        Ok(())
    }

    pub fn pending(&self) -> u64 {
        self.pending
    }

    /// A pending signal that is no longer blocked, removed from the pending set.
    pub fn next(&mut self) -> Option<u32> {
        let ready = self.pending & !self.mask;
        let signal = (1..=LAST).find(|s| ready & bit(*s) != 0)?;
        self.pending &= !bit(signal);
        Some(signal)
    }

    /// The program sends itself `signal` (1 to 64).
    pub fn raise(&mut self, signal: u32) -> Result<Delivery, Errno> {
        let [handler, ..] = *self.slot(signal)?;
        let ignored = match handler {
            SIG_IGN => true,
            // Stopping a program needs somebody who can continue it: ignored for now.
            SIG_DFL => matches!(
                signal,
                raw::SIGCHLD
                    | raw::SIGCONT
                    | raw::SIGURG
                    | raw::SIGWINCH
                    | raw::SIGSTOP
                    | raw::SIGTSTP
                    | raw::SIGTTIN
                    | raw::SIGTTOU
            ),
            _ => false,
        };
        if self.mask & bit(signal) != 0 {
            self.pending |= bit(signal);
            return Ok(Delivery::Pending);
        }
        if ignored {
            return Ok(Delivery::Ignored);
        }
        if handler > SIG_IGN {
            return Err(Errno::ENOSYS);
        }
        Ok(Delivery::Kill(signal))
    }

    /// `sigaltstack` with a new stack.
    pub fn set_alt_stack(&mut self, [address, flags, size]: [u64; 3]) -> Result<(), Errno> {
        // The flags are 32 bits followed by padding.
        let flags = flags & u64::from(u32::MAX);
        self.alt_stack = match flags & !u64::from(raw::SS_AUTODISARM) {
            SS_DISABLE => [0, SS_DISABLE, 0],
            0 if size < MIN_STACK => return Err(Errno::ENOMEM),
            0 => [address, flags, size],
            _ => return Err(Errno::EINVAL),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_signal_waits_for_the_mask() {
        let mut s = Signals::new();
        s.change_mask(raw::SIG_SETMASK, u64::MAX).unwrap();
        assert_eq!(s.raise(raw::SIGABRT), Ok(Delivery::Pending));
        assert_eq!(s.raise(raw::SIGKILL), Ok(Delivery::Kill(raw::SIGKILL)));
        assert_eq!((s.next(), s.pending()), (None, 1 << 5));
        s.change_mask(raw::SIG_UNBLOCK, 1 << 5).unwrap();
        assert_eq!((s.next(), s.next()), (Some(raw::SIGABRT), None));
        assert_eq!(s.change_mask(3, 0), Err(Errno::EINVAL));
    }

    #[test]
    fn actions_decide_what_a_signal_does() {
        let mut s = Signals::new();
        assert_eq!(s.raise(raw::SIGCHLD), Ok(Delivery::Ignored));
        assert_eq!(s.raise(raw::SIGTERM), Ok(Delivery::Kill(raw::SIGTERM)));
        assert_eq!(
            s.action(raw::SIGTERM, Some([SIG_IGN, 1, 2, u64::MAX])),
            Ok([0; 4])
        );
        assert_eq!(s.raise(raw::SIGTERM), Ok(Delivery::Ignored));
        assert_eq!(
            s.action(raw::SIGTERM, None),
            Ok([SIG_IGN, 1, 2, !unblockable()])
        );
        s.action(raw::SIGTERM, Some([0x40_0000, 0, 0, 0])).unwrap();
        assert_eq!(s.raise(raw::SIGTERM), Err(Errno::ENOSYS));
        for signal in [0, 65, u32::MAX] {
            assert_eq!(s.action(signal, None), Err(Errno::EINVAL));
        }
        assert_eq!(
            s.action(raw::SIGKILL, Some([1, 0, 0, 0])),
            Err(Errno::EINVAL)
        );
        assert!(s.action(raw::SIGKILL, None).is_ok());
    }

    #[test]
    fn the_alternative_stack_is_checked() {
        let mut s = Signals::new();
        assert_eq!(s.set_alt_stack([0x1000, 0, 100]), Err(Errno::ENOMEM));
        assert_eq!(s.set_alt_stack([0x1000, 1, 8192]), Err(Errno::EINVAL));
        // Garbage in the padding after the flags does not matter.
        s.set_alt_stack([0x1000, 7 << 32, 8192]).unwrap();
        assert_eq!(s.alt_stack, [0x1000, 0, 8192]);
        s.set_alt_stack([0x1000, SS_DISABLE, 8192]).unwrap();
        assert_eq!(s.alt_stack, [0, SS_DISABLE, 0]);
    }
}

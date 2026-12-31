// SPDX-License-Identifier: MIT OR Apache-2.0

//! Signal state: what each signal does, which are blocked and which wait.

use crate::Errno;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use linux_raw_sys::general as raw;

/// The highest signal number.
const LAST: u32 = 64;
/// Of a set of signals, in bytes.
pub const SIGNAL_SET: u64 = 8;
/// `struct sigaltstack` flags.
const SS_DISABLE: u64 = raw::SS_DISABLE as u64;
const SS_ONSTACK: u64 = raw::SS_ONSTACK as u64;
const SS_AUTODISARM: u64 = raw::SS_AUTODISARM as u64;
const MIN_STACK: u64 = raw::MINSIGSTKSZ as u64;
const SIG_DFL: u64 = 0;
const SIG_IGN: u64 = 1;

/// `struct kernel_sigaction` as its four words: handler, flags, restorer, mask.
pub type Action = [u64; 4];

/// `struct siginfo` without what is always 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub signal: u32,
    pub code: i32,
    pub detail: Detail,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Detail {
    None,
    Sender {
        pid: u32,
        user: u32,
    },
    Address(u64),
    Child {
        pid: u32,
        user: u32,
        status: i32,
    },
    /// A system call that a filter stopped: the address after it, its number, and what the filter added.
    Call {
        address: u64,
        number: u32,
        architecture: u32,
        data: u32,
    },
}

/// What happens when a signal reaches the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Ignored,
    Handler(Action),
    /// The program ends.
    Kill,
    /// The program stops until somebody sends `SIGCONT`.
    Stop,
}

/// The signals that wait. At most one of each kind; Linux keeps several of the real-time ones.
#[derive(Clone, Debug)]
struct Pending {
    /// Which ones, as a set: every system call asks.
    set: u64,
    infos: [Option<Info>; LAST as usize],
}

impl Pending {
    const NONE: Pending = Pending {
        set: 0,
        infos: [None; LAST as usize],
    };

    fn put(&mut self, info: Info) {
        let slot = index(info.signal).ok().and_then(|i| self.infos.get_mut(i));
        if let Some(slot @ None) = slot {
            *slot = Some(info);
            self.set |= bit(info.signal);
        }
    }

    /// Take the lowest signal in `wanted`.
    fn take(&mut self, wanted: u64) -> Option<Info> {
        let found = self.set & wanted;
        let info = self.infos.get_mut(found.trailing_zeros() as usize)?.take();
        self.set &= !found.isolate_lowest_one();
        info
    }
}

/// The signals that a thread blocks. Only the thread itself changes it, also without the host's lock ([`crate::Quick`]).
#[derive(Debug)]
pub struct Mask(Arc<AtomicU64>);

impl Mask {
    fn new(mask: u64) -> Mask {
        Mask(Arc::new(AtomicU64::new(mask)))
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    pub fn set(&self, mask: u64) {
        self.0.store(mask & !unblockable(), Ordering::SeqCst);
    }

    /// The same one, not a copy.
    pub fn share(&self) -> Mask {
        Mask(self.0.clone())
    }

    pub fn is_same(&self, other: &Mask) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Another one with the same signals, for another thread or program.
impl Clone for Mask {
    fn clone(&self) -> Mask {
        Mask::new(self.get())
    }
}

/// What `rt_sigprocmask` makes of `mask`. `None` if there is no such way to change it.
pub fn changed_mask(mask: u64, how: u32, set: u64) -> Option<u64> {
    let mask = match how {
        raw::SIG_BLOCK => mask | set,
        raw::SIG_UNBLOCK => mask & !set,
        raw::SIG_SETMASK => set,
        _ => return None,
    };
    Some(mask & !unblockable())
}

/// The part that each thread has for itself.
#[derive(Clone, Debug)]
pub struct Own {
    mask: Mask,
    /// The mask to go back to after the handler, when a system call set another one for its wait.
    pub mask_after: Option<u64>,
    /// Signals for this thread only.
    pending: Pending,
    /// Address, flags, size.
    alt_stack: [u64; 3],
}

#[derive(Clone, Debug)]
pub struct Signals {
    actions: [Action; LAST as usize],
    /// Signals that any thread can take.
    pending: Pending,
    /// Those of the current thread.
    pub own: Own,
    /// It is the first program of a namespace: what it does not handle does not end or stop it. `SIGKILL` and `SIGSTOP`
    /// do, but the host lets those only through from outside.
    pub first: bool,
}

impl Own {
    pub fn new() -> Own {
        Own {
            mask: Mask::new(0),
            mask_after: None,
            pending: Pending::NONE,
            alt_stack: [0, SS_DISABLE, 0],
        }
    }

    pub fn mask(&self) -> u64 {
        self.mask.get()
    }

    pub fn shared_mask(&self) -> &Mask {
        &self.mask
    }

    /// Drop the signals in `set`.
    pub fn forget(&mut self, set: u64) {
        while self.pending.take(set).is_some() {}
    }

    /// A thread starts with the mask of the one that made it.
    pub fn for_new_thread(&self) -> Own {
        Own {
            mask: self.mask.clone(),
            ..Own::new()
        }
    }
}

fn index(signal: u32) -> Result<usize, Errno> {
    let index = signal.checked_sub(1).ok_or(Errno::EINVAL)?;
    if signal <= LAST {
        Ok(index as usize)
    } else {
        Err(Errno::EINVAL)
    }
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

/// These stop a program that does not handle them.
fn stops() -> u64 {
    bit(raw::SIGSTOP) | bit(raw::SIGTSTP) | bit(raw::SIGTTIN) | bit(raw::SIGTTOU)
}

/// What does not wait any more when `signal` is sent: stopping and continuing cancel each other.
pub fn cancelled(signal: u32) -> u64 {
    match bit(signal) {
        set if set & stops() != 0 => bit(raw::SIGCONT),
        set if set == bit(raw::SIGCONT) => stops(),
        _ => 0,
    }
}

impl Signals {
    pub fn new() -> Signals {
        Signals {
            actions: [[0; 4]; LAST as usize],
            pending: Pending::NONE,
            own: Own::new(),
            first: false,
        }
    }

    /// For a program that `fork` made: nothing waits.
    pub fn child(mut self) -> Signals {
        self.pending = Pending::NONE;
        self.own.pending = Pending::NONE;
        self.first = false;
        self
    }

    /// `execve` takes the handlers away, and the stack they used. Ignored signals stay ignored.
    pub fn forget_handlers(&mut self) {
        for action in &mut self.actions {
            *action = [
                if action[0] == SIG_IGN {
                    SIG_IGN
                } else {
                    SIG_DFL
                },
                0,
                0,
                0,
            ];
        }
        self.own.alt_stack = [0, SS_DISABLE, 0];
    }

    /// `rt_sigaction`: the old action, after setting the new one if there is one.
    pub fn action(&mut self, signal: u32, new: Option<Action>) -> Result<Action, Errno> {
        if new.is_some() && bit(signal) & unblockable() != 0 {
            return Err(Errno::EINVAL);
        }
        let slot = self.actions.get_mut(index(signal)?).ok_or(Errno::EINVAL)?;
        let old = *slot;
        if let Some([handler, flags, restorer, mask]) = new {
            *slot = [handler, flags, restorer, mask & !unblockable()];
            if self.delivery(signal) == Delivery::Ignored {
                self.take(bit(signal));
            }
        }
        Ok(old)
    }

    pub fn delivery(&self, signal: u32) -> Delivery {
        let action = index(signal)
            .ok()
            .and_then(|i| self.actions.get(i))
            .copied()
            .unwrap_or_default();
        match (action[0], signal) {
            (SIG_IGN, _) => Delivery::Ignored,
            (SIG_DFL, raw::SIGCHLD | raw::SIGCONT | raw::SIGURG | raw::SIGWINCH) => {
                Delivery::Ignored
            }
            (SIG_DFL, _) if self.first && bit(signal) & unblockable() == 0 => Delivery::Ignored,
            (SIG_DFL, _) if bit(signal) & stops() != 0 => Delivery::Stop,
            (SIG_DFL, _) => Delivery::Kill,
            _ => Delivery::Handler(action),
        }
    }

    pub fn mask(&self) -> u64 {
        self.own.mask()
    }

    pub fn is_blocked(&self, signal: u32) -> bool {
        self.mask() & bit(signal) != 0
    }

    pub fn set_mask(&mut self, mask: u64) {
        self.own.mask.set(mask);
    }

    /// `rt_sigprocmask` with a new set.
    pub fn change_mask(&mut self, how: u32, set: u64) -> Result<(), Errno> {
        self.set_mask(changed_mask(self.mask(), how, set).ok_or(Errno::EINVAL)?);
        Ok(())
    }

    /// The signals that wait for the current thread, as a set.
    pub fn pending(&self) -> u64 {
        self.waiting(&self.own)
    }

    /// The signals that wait for this thread, blocked or not.
    pub fn waiting(&self, own: &Own) -> u64 {
        self.pending.set | own.pending.set
    }

    /// Somebody sends the program a signal. It waits here until [`Signals::next`]. One that would be
    /// ignored is only kept when it is in `blocked`.
    pub fn send(&mut self, info: Info, blocked: u64) -> Result<(), Errno> {
        index(info.signal)?;
        if blocked & bit(info.signal) != 0 || self.delivery(info.signal) != Delivery::Ignored {
            self.pending.put(info);
        }
        Ok(())
    }

    /// The same for one thread.
    pub fn send_to(&self, own: &mut Own, info: Info) -> Result<(), Errno> {
        index(info.signal)?;
        let blocked = own.mask() & bit(info.signal) != 0;
        if blocked || self.delivery(info.signal) != Delivery::Ignored {
            own.pending.put(info);
        }
        Ok(())
    }

    pub fn send_to_current(&mut self, info: Info) -> Result<(), Errno> {
        index(info.signal)?;
        if self.is_blocked(info.signal) || self.delivery(info.signal) != Delivery::Ignored {
            self.own.pending.put(info);
        }
        Ok(())
    }

    /// Take the lowest waiting signal in `set`.
    pub fn take(&mut self, set: u64) -> Option<Info> {
        self.own
            .pending
            .take(set)
            .or_else(|| self.pending.take(set))
    }

    /// Take a signal that is not blocked and does not stop the program.
    pub fn next(&mut self) -> Option<Info> {
        self.take(!self.mask() & !self.stopping())
    }

    /// Take one that is not blocked and stops the program.
    pub fn next_stop(&mut self) -> Option<Info> {
        self.take(!self.mask() & self.stopping())
    }

    /// The signals that stop the program now.
    fn stopping(&self) -> u64 {
        let default = |signal: &u32| self.delivery(*signal) == Delivery::Stop;
        [raw::SIGSTOP, raw::SIGTSTP, raw::SIGTTIN, raw::SIGTTOU]
            .into_iter()
            .filter(default)
            .fold(0, |set, signal| set | bit(signal))
    }

    /// Whether a wait has to end because of a signal. One that stops the program does not end it: the wait
    /// goes on with the program.
    pub fn interrupt(&self) -> bool {
        self.disturbs(self.pending() & !self.mask() & !self.stopping())
    }

    /// Whether a thread has something to do because of a signal.
    pub fn interrupts(&self, own: &Own) -> bool {
        self.disturbs(self.waiting(own) & !own.mask())
    }

    /// Whether there is a signal in `set` that is not ignored.
    fn disturbs(&self, set: u64) -> bool {
        set != 0
            && (1..=LAST)
                .any(|signal| set & bit(signal) != 0 && self.delivery(signal) != Delivery::Ignored)
    }

    /// Whether `SIGKILL` waits for this thread.
    pub fn is_killed(&self, own: &Own) -> bool {
        self.waiting(own) & bit(raw::SIGKILL) != 0
    }

    /// Drop the signals in `set` that wait for the program or the current thread.
    pub fn forget(&mut self, set: u64) {
        while self.take(set).is_some() {}
    }

    /// The handler for `signal` starts.
    pub fn handling(&mut self, signal: u32, action: Action) {
        let [_, flags, _, mask] = action;
        let has = |flag: u32| flags & u64::from(flag) != 0;
        let itself = if has(raw::SA_NODEFER) { 0 } else { bit(signal) };
        self.set_mask(self.mask() | mask | itself);
        if has(raw::SA_RESETHAND)
            && let Some(slot) = index(signal).ok().and_then(|i| self.actions.get_mut(i))
        {
            *slot = [SIG_DFL; 4];
        }
        if self.own.alt_stack[1] & SS_AUTODISARM != 0 {
            self.own.alt_stack = [0, SS_DISABLE, 0];
        }
    }

    /// Where a handler that wants the alternative stack starts, if it is not used already.
    pub fn alt_stack_top(&self, stack: u64) -> Option<u64> {
        let [address, flags, size] = self.own.alt_stack;
        let usable = flags & SS_DISABLE == 0 && !self.on_alt_stack(stack);
        usable.then(|| address.saturating_add(size))
    }

    fn on_alt_stack(&self, stack: u64) -> bool {
        let [address, flags, size] = self.own.alt_stack;
        // With SS_AUTODISARM it is never seen in use: the handler starts with it disabled.
        flags & (SS_DISABLE | SS_AUTODISARM) == 0
            && stack > address
            && stack.saturating_sub(address) <= size
    }

    /// `struct sigaltstack` as a program with this stack pointer sees it.
    pub fn alt_stack(&self, stack: u64) -> [u64; 3] {
        let [address, flags, size] = self.own.alt_stack;
        let used = if self.on_alt_stack(stack) {
            SS_ONSTACK
        } else {
            0
        };
        [address, flags | used, size]
    }

    /// `sigaltstack` with a new stack.
    pub fn set_alt_stack(
        &mut self,
        stack: u64,
        [address, flags, size]: [u64; 3],
    ) -> Result<(), Errno> {
        // The flags are 32 bits followed by padding.
        let flags = flags & u64::from(u32::MAX);
        if self.on_alt_stack(stack) {
            return Err(Errno::EPERM);
        }
        self.own.alt_stack = match flags & !SS_AUTODISARM {
            SS_DISABLE => [0, SS_DISABLE, 0],
            0 | SS_ONSTACK if size < MIN_STACK => return Err(Errno::ENOMEM),
            0 | SS_ONSTACK => [address, flags & SS_AUTODISARM, size],
            _ => return Err(Errno::EINVAL),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(signal: u32) -> Info {
        Info {
            signal,
            code: 0,
            detail: Detail::None,
        }
    }

    #[test]
    fn a_blocked_signal_waits_for_the_mask() {
        let mut s = Signals::new();
        s.set_mask(u64::MAX);
        for signal in [raw::SIGTERM, raw::SIGABRT, raw::SIGABRT] {
            s.send(info(signal), s.mask()).unwrap();
        }
        assert_eq!(
            (s.next(), s.pending(), s.interrupt()),
            (None, 1 << 5 | 1 << 14, false)
        );
        s.send(info(raw::SIGKILL), s.mask()).unwrap();
        assert_eq!((s.interrupt(), s.next()), (true, Some(info(raw::SIGKILL))));
        s.change_mask(raw::SIG_UNBLOCK, 1 << 5).unwrap();
        assert_eq!((s.next(), s.next()), (Some(info(raw::SIGABRT)), None));
        assert_eq!(s.change_mask(3, 0), Err(Errno::EINVAL));
        // Nobody is interested any more.
        s.action(raw::SIGTERM, Some([SIG_IGN, 0, 0, 0])).unwrap();
        assert_eq!(s.pending(), 0);
    }

    #[test]
    fn actions_decide_what_a_signal_does() {
        let mut s = Signals::new();
        assert_eq!(s.delivery(raw::SIGCHLD), Delivery::Ignored);
        assert_eq!(s.delivery(raw::SIGTERM), Delivery::Kill);
        assert_eq!(
            s.action(raw::SIGTERM, Some([SIG_IGN, 1, 2, u64::MAX])),
            Ok([0; 4])
        );
        s.send(info(raw::SIGTERM), s.mask()).unwrap();
        assert_eq!(s.pending(), 0);
        assert_eq!(
            s.action(raw::SIGTERM, None),
            Ok([SIG_IGN, 1, 2, !unblockable()])
        );
        for signal in [0, 65, u32::MAX] {
            assert_eq!(s.action(signal, None), Err(Errno::EINVAL));
            assert_eq!(s.send(info(signal), s.mask()), Err(Errno::EINVAL));
        }
        assert_eq!(
            s.action(raw::SIGKILL, Some([1, 0, 0, 0])),
            Err(Errno::EINVAL)
        );
        assert!(s.action(raw::SIGKILL, None).is_ok());
    }

    #[test]
    fn a_stop_ends_no_wait() {
        let mut s = Signals::new();
        s.send(info(raw::SIGTSTP), s.mask()).unwrap();
        assert!(s.interrupts(&s.own) && !s.interrupt());
        assert_eq!((s.next(), s.next_stop()), (None, Some(info(raw::SIGTSTP))));
        // With a handler it is a signal like others.
        s.action(raw::SIGTSTP, Some([0x40_0000, 0, 0, 0])).unwrap();
        s.send(info(raw::SIGTSTP), s.mask()).unwrap();
        assert!(s.interrupt() && s.next_stop().is_none());
        s.forget(cancelled(raw::SIGCONT));
        assert_eq!(s.pending(), 0);
    }

    #[test]
    fn a_handler_blocks_its_own_signal() {
        let mut s = Signals::new();
        let once = [0x40_0000, u64::from(raw::SA_RESETHAND), 0, 1];
        s.action(raw::SIGTERM, Some(once)).unwrap();
        assert_eq!(s.delivery(raw::SIGTERM), Delivery::Handler(once));
        s.handling(raw::SIGTERM, once);
        assert_eq!(
            (s.mask(), s.delivery(raw::SIGTERM)),
            (1 << 14 | 1, Delivery::Kill)
        );
        s.set_mask(0);
        s.handling(raw::SIGTERM, [0x40_0000, u64::from(raw::SA_NODEFER), 0, 0]);
        assert_eq!(s.mask(), 0);
    }

    #[test]
    fn the_alternative_stack_is_checked() {
        let mut s = Signals::new();
        assert_eq!(s.set_alt_stack(0, [0x1000, 0, 100]), Err(Errno::ENOMEM));
        assert_eq!(s.set_alt_stack(0, [0x1000, 4, 8192]), Err(Errno::EINVAL));
        assert_eq!(s.alt_stack_top(0), None);
        // Garbage in the padding after the flags does not matter.
        s.set_alt_stack(0, [0x1000, 7 << 32, 8192]).unwrap();
        assert_eq!(
            (s.alt_stack(0x1000), s.alt_stack_top(0x1000)),
            ([0x1000, 0, 8192], Some(0x3000))
        );
        assert_eq!(
            (s.alt_stack(0x3000), s.alt_stack_top(0x3000)),
            ([0x1000, 1, 8192], None)
        );
        assert_eq!(s.set_alt_stack(0x2000, [0x1000, 2, 0]), Err(Errno::EPERM));
        s.set_alt_stack(0, [0x1000, SS_DISABLE, 8192]).unwrap();
        assert_eq!(s.alt_stack(0x2000), [0, SS_DISABLE, 0]);
    }
}

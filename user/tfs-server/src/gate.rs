// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who may change the system, and until when (ADR-0064 section 3).
//!
//! The file manager asks through its grant on the home (`SYSTEM_ASK`). The password comes through
//! `tfs-unlock`, from the view behind Ctrl+Alt+Del, which never learns whose grant it is for. All
//! times are of a clock that only goes forward, so setting the time prolongs nothing.

use super::{Code, Service};
use crate::protocol::{
    ERR_INTERNAL, ERR_MALFORMED, ERR_NOT_FOUND, ERR_SYSTEM_LOCKED, ERR_TRY_LATER, ERR_UNLOCK_COST,
    ERR_WRONG_SECRET, NEEDS_NOTHING, NEEDS_PASSWORD, NEEDS_WORDS, SYSTEM_ASK_SECONDS,
    SYSTEM_LOCKED, SYSTEM_UNLOCK_SECONDS, SYSTEM_UNLOCKED, SYSTEM_WAITS,
};
use tfs::dev::BlockDevice;
use tfs::keys::{KeysError, Secret, SecretCheck, SlotKind, UnlockLimits};
use zeroize::Zeroizing;

const SECOND: u64 = 1_000_000_000;
/// Wrong passwords before there is a wait.
const FREE_TRIES: u32 = 5;
/// The wait after them, doubled for each further wrong password.
const FIRST_WAIT: u64 = 60 * SECOND;
const LONGEST_WAIT: u64 = 3600 * SECOND;

/// A grant, by its number, and when it is over.
type Until = (u64, u64);

#[derive(Default)]
pub(super) struct Gate {
    asked: Option<Until>,
    open: Option<Until>,
    /// Wrong passwords since the last right one.
    wrong: u32,
    /// No password is tried before this.
    wait: u64,
}

/// The rest of `until` if it is for `badge` and not over.
fn left(until: Option<Until>, badge: u64, now: u64) -> Option<u64> {
    let (of, end) = until?;
    (of == badge && now < end).then(|| end - now)
}

impl Gate {
    pub fn is_open(&self, badge: u64, now: u64) -> bool {
        left(self.open, badge, now).is_some()
    }

    pub fn ask(&mut self, badge: u64, now: u64) {
        if !self.is_open(badge, now) {
            self.asked = Some((badge, now.saturating_add(SYSTEM_ASK_SECONDS * SECOND)));
        }
    }

    pub fn lock(&mut self, badge: u64) {
        for until in [&mut self.asked, &mut self.open] {
            if until.is_some_and(|(of, _)| of == badge) {
                *until = None;
            }
        }
    }

    /// `SYSTEM_*` state and whole seconds left, rounded up.
    pub fn state(&self, badge: u64, now: u64) -> (u8, u32) {
        let seconds = |left: u64| left.div_ceil(SECOND) as u32;
        if let Some(left) = left(self.open, badge, now) {
            (SYSTEM_UNLOCKED, seconds(left))
        } else if let Some(left) = left(self.asked, badge, now) {
            (SYSTEM_WAITS, seconds(left))
        } else {
            (SYSTEM_LOCKED, 0)
        }
    }

    /// Whose question stands.
    pub fn asked(&self, now: u64) -> Option<u64> {
        let (badge, end) = self.asked?;
        (now < end).then_some(badge)
    }

    /// Count a try before it is made: nobody gets one for free by stopping it.
    fn try_password(&mut self, now: u64) -> Result<(), Code> {
        if now < self.wait {
            return Err(ERR_TRY_LATER);
        }
        self.wrong = self.wrong.saturating_add(1);
        if let Some(more) = self.wrong.checked_sub(FREE_TRIES) {
            let wait = FIRST_WAIT << more.min(6);
            self.wait = now.saturating_add(wait.min(LONGEST_WAIT));
        }
        Ok(())
    }

    fn right_password(&mut self) {
        self.wrong = 0;
        self.wait = 0;
    }
}

/// An unlock that has begun ([`Service::unlock_begin`]).
pub struct Attempt {
    /// Whom it is for. `None` is only a check of the password, which opens nothing.
    badge: Option<u64>,
    /// `NEEDS_*`.
    needs: u8,
    /// `None` in a pool that is not encrypted: there is no password.
    check: Option<SecretCheck>,
}

impl Attempt {
    /// Whether what the user typed opens the pool. The recovery words do only in a pool without a password: otherwise
    /// they are for the day when it is lost.
    pub fn try_typed(&self, typed: &[u8], limits: UnlockLimits) -> Result<(), Code> {
        let Some(check) = &self.check else {
            return match typed {
                [] => Ok(()),
                _ => Err(ERR_MALFORMED),
            };
        };
        let key;
        let secret = if self.needs == NEEDS_WORDS {
            let words = core::str::from_utf8(typed).map_err(|_| ERR_WRONG_SECRET)?;
            key = tfs::words::parse_recovery_words(words)
                .map(Zeroizing::new)
                .map_err(|_| ERR_WRONG_SECRET)?;
            Secret::Recovery(&key)
        } else {
            Secret::Password(typed)
        };
        check.check(secret, limits).map_err(|e| match e {
            KeysError::WrongSecret => ERR_WRONG_SECRET,
            KeysError::UnlockCostExceeded | KeysError::Kdf => ERR_UNLOCK_COST,
            _ => ERR_INTERNAL,
        })
    }
}

impl<D: BlockDevice> Service<D> {
    /// What an unlock needs (`NEEDS_*`).
    fn needs(&mut self) -> u8 {
        if !self.sealed {
            return NEEDS_NOTHING;
        }
        let keys = self.fs.as_mut().and_then(|fs| fs.tree().keystore());
        match keys.is_some_and(|keys| keys.slots().any(|(_, kind, _)| kind == SlotKind::Password)) {
            true => NEEDS_PASSWORD,
            false => NEEDS_WORDS,
        }
    }

    /// Whether an unlock is asked for, and what it needs (`NEEDS_*`).
    pub fn unlock_asked(&mut self) -> (bool, u8) {
        let asked = self.gate.asked((self.clock)());
        // A grant that is gone, because Files is, asks for nothing.
        (
            asked.is_some_and(|badge| self.grants.has(badge)),
            self.needs(),
        )
    }

    /// What was typed is then checked without the service ([`Attempt::try_typed`]): it takes seconds, and files are
    /// to be had meanwhile.
    pub fn unlock_begin(&mut self) -> Result<Attempt, Code> {
        let badge = self.gate.asked((self.clock)()).ok_or(ERR_NOT_FOUND)?;
        if !self.grants.has(badge) {
            return Err(ERR_NOT_FOUND);
        }
        self.attempt(Some(badge))
    }

    /// `SYSTEM_CHECK`: the same, and [`Self::unlock_end`] then opens nothing.
    pub fn check_begin(&mut self) -> Result<Attempt, Code> {
        self.attempt(None)
    }

    fn attempt(&mut self, badge: Option<u64>) -> Result<Attempt, Code> {
        let needs = self.needs();
        if needs == NEEDS_NOTHING {
            let check = None;
            return Ok(Attempt {
                badge,
                needs,
                check,
            });
        }
        let fs = self.fs.as_mut().ok_or(ERR_INTERNAL)?;
        let keys = fs.tree().keystore().ok_or(ERR_INTERNAL)?;
        let check = Some(keys.secret_check());
        // Nobody guesses a key of 256 bits, but a user can mistype one of 24 words more than five times.
        if needs == NEEDS_PASSWORD {
            self.gate.try_password((self.clock)())?;
        }
        Ok(Attempt {
            badge,
            needs,
            check,
        })
    }

    /// `result` is what [`Attempt::try_typed`] gave. Without a snapshot nothing is unlocked.
    pub fn unlock_end(&mut self, attempt: &Attempt, result: Result<(), Code>) -> Result<(), Code> {
        result?;
        self.gate.right_password();
        let Some(badge) = attempt.badge else {
            return Ok(());
        };
        let now = (self.clock)();
        // The question may have been taken back or replaced meanwhile.
        if self.gate.asked(now) != Some(badge) || !self.grants.has(badge) {
            return Err(ERR_NOT_FOUND);
        }
        if self.sealed {
            self.settle();
            self.save_new_changes()?;
        }
        self.gate.asked = None;
        self.gate.open = Some((badge, now.saturating_add(SYSTEM_UNLOCK_SECONDS * SECOND)));
        Ok(())
    }

    /// Whether the system is open now, for the panel to show.
    pub fn any_unlocked(&self) -> bool {
        let now = (self.clock)();
        let open = self.gate.open;
        open.is_some_and(|(badge, _)| self.gate.is_open(badge, now) && self.grants.has(badge))
    }

    pub(super) fn unlocked(&self, badge: u64) -> Result<(), Code> {
        match self.gate.is_open(badge, (self.clock)()) {
            true => Ok(()),
            false => Err(ERR_SYSTEM_LOCKED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        CHANGES_LIST, FAILURE, GRANT, MKDIR, REVOKE_APP, RIGHT_READ, RIGHT_WRITE, SYSTEM_ASK,
        SYSTEM_LOCK, SYSTEM_RESTORE,
    };
    use crate::service::{MAX_REPLY, NewKeys, unlock_limits};
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use std::cell::Cell;
    use tfs::dev::MemDevice;
    use tfs::keys::Argon2Params;

    std::thread_local!(static NOW: Cell<u64> = const { Cell::new(SECOND) });

    fn wait(seconds: u64) {
        NOW.set(NOW.get() + seconds * SECOND);
    }

    struct Count(u8);
    impl tfs::crypto::Entropy for Count {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), tfs::crypto::EntropyError> {
            for b in out {
                self.0 = self.0.wrapping_mul(5).wrapping_add(1);
                *b = self.0;
            }
            Ok(())
        }
    }

    fn call(s: &mut Service, badge: u64, op: u32, payload: &[u8]) -> Result<Vec<u8>, Code> {
        let mut out = [0; MAX_REPLY];
        let answer = s.handle_powerbox(badge, op, payload, &mut out, 5);
        match answer.op {
            FAILURE => Err(u32::from_le_bytes(out[..4].try_into().unwrap())),
            _ => Ok(out[..answer.len].to_vec()),
        }
    }

    /// An encrypted pool with the password `right`, and the grant of the file manager on the home.
    fn sealed() -> (Service, u64) {
        let keys = NewKeys {
            recovery: &[5; 32],
            password: Some((b"right", Argon2Params::MIN)),
        };
        let d = MemDevice::new(2048);
        let s = Service::create_sealed(d, [9; 32], keys, Box::new(Count(1)), 1).unwrap();
        with_grant(s)
    }

    fn with_grant(mut s: Service) -> (Service, u64) {
        s.set_random(|| Some([3; 32]));
        s.set_clock(|| NOW.get());
        call(&mut s, 0, MKDIR, b"/user").unwrap();
        let badge = grant(&mut s, 7);
        (s, badge)
    }

    fn grant(s: &mut Service, app: u64) -> u64 {
        let rights = [RIGHT_READ | RIGHT_WRITE];
        let payload = [&rights[..], &app.to_le_bytes(), b"/user"].concat();
        let reply = call(s, 0, GRANT, &payload).unwrap();
        u64::from_le_bytes(reply[..8].try_into().unwrap())
    }

    fn state(s: &mut Service, badge: u64) -> (u8, u32) {
        let r = call(s, badge, SYSTEM_ASK, &[0]).unwrap();
        (r[0], u32::from_le_bytes(r[1..].try_into().unwrap()))
    }

    fn unlock(s: &mut Service, password: &[u8]) -> Result<(), Code> {
        let attempt = s.unlock_begin()?;
        let result = attempt.try_typed(password, unlock_limits(Argon2Params::MIN.m_kib));
        s.unlock_end(&attempt, result)
    }

    /// The system is open for `badge`: the op gets as far as finding nothing to restore.
    fn open(s: &mut Service, badge: u64) -> bool {
        match call(s, badge, SYSTEM_RESTORE, b"logo.png") {
            Err(ERR_NOT_FOUND) => true,
            Err(ERR_SYSTEM_LOCKED) => false,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_password_unlocks_for_ten_minutes_after_a_snapshot() {
        let (mut s, badge) = sealed();
        assert_eq!(s.unlock_asked(), (false, NEEDS_PASSWORD));
        assert_eq!(unlock(&mut s, b"right"), Err(ERR_NOT_FOUND));
        assert_eq!(state(&mut s, badge), (SYSTEM_LOCKED, 0));
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(s.unlock_asked(), (true, NEEDS_PASSWORD));
        assert_eq!(state(&mut s, badge), (SYSTEM_WAITS, 120));
        assert_eq!(unlock(&mut s, b"wrong"), Err(ERR_WRONG_SECRET));
        assert!(!open(&mut s, badge));
        assert_eq!(call(&mut s, 0, CHANGES_LIST, b""), Ok(Vec::new()));

        assert_eq!(unlock(&mut s, b"right"), Ok(()));
        assert_eq!(s.unlock_asked(), (false, NEEDS_PASSWORD));
        assert_eq!(call(&mut s, 0, CHANGES_LIST, b"").unwrap().len(), 16);
        assert!(open(&mut s, badge));
        // Not for another grant, also of the same app.
        let other = grant(&mut s, 7);
        assert!(!open(&mut s, other));
        assert_eq!(state(&mut s, other), (SYSTEM_LOCKED, 0));
        wait(599);
        assert!(open(&mut s, badge) && s.any_unlocked());
        assert_eq!(state(&mut s, badge), (SYSTEM_UNLOCKED, 1));
        // To ask again while it is open does not make it longer.
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        wait(1);
        assert!(!open(&mut s, badge) && !s.any_unlocked());
        assert_eq!(state(&mut s, badge), (SYSTEM_LOCKED, 0));
    }

    #[test]
    fn a_question_ends_by_itself_when_taken_back_and_with_the_one_who_asked() {
        let (mut s, badge) = sealed();
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        wait(120);
        assert_eq!(s.unlock_asked(), (false, NEEDS_PASSWORD));
        assert_eq!(unlock(&mut s, b"right"), Err(ERR_NOT_FOUND));

        // While the password is being checked, too.
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        let attempt = s.unlock_begin().unwrap();
        call(&mut s, badge, SYSTEM_LOCK, b"").unwrap();
        assert_eq!(s.unlock_end(&attempt, Ok(())), Err(ERR_NOT_FOUND));
        // Another question that came instead is not answered by this password.
        let other = grant(&mut s, 8);
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        let attempt = s.unlock_begin().unwrap();
        call(&mut s, other, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(s.unlock_end(&attempt, Ok(())), Err(ERR_NOT_FOUND));
        assert!(!open(&mut s, other) && !open(&mut s, badge));

        call(&mut s, 0, REVOKE_APP, &8u64.to_le_bytes()).unwrap();
        assert_eq!(s.unlock_asked(), (false, NEEDS_PASSWORD));
        assert!(s.unlock_begin().is_err());
    }

    #[test]
    fn a_check_of_the_password_opens_nothing_and_counts_as_a_try() {
        let (mut s, badge) = sealed();
        let check = |s: &mut Service, password: &[u8]| {
            let attempt = s.check_begin()?;
            let result = attempt.try_typed(password, unlock_limits(Argon2Params::MIN.m_kib));
            s.unlock_end(&attempt, result)
        };
        // Nobody has to ask Files' question, and one that stands is not answered.
        assert_eq!(check(&mut s, b"right"), Ok(()));
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(check(&mut s, b"right"), Ok(()));
        assert!(!open(&mut s, badge) && !s.any_unlocked());
        assert_eq!(s.unlock_asked(), (true, NEEDS_PASSWORD));
        assert_eq!(call(&mut s, 0, CHANGES_LIST, b""), Ok(Vec::new()));
        for _ in 0..4 {
            assert_eq!(check(&mut s, b"wrong"), Err(ERR_WRONG_SECRET));
        }
        assert_eq!(unlock(&mut s, b"wrong"), Err(ERR_WRONG_SECRET));
        assert_eq!(check(&mut s, b"right"), Err(ERR_TRY_LATER));
        assert_eq!(unlock(&mut s, b"right"), Err(ERR_TRY_LATER));

        let mut s = Service::new(2048, [7; 32], 1).unwrap();
        assert_eq!(check(&mut s, b""), Ok(()));
        assert_eq!(check(&mut s, b"x"), Err(ERR_MALFORMED));
    }

    #[test]
    fn the_user_can_lock_again() {
        let (mut s, badge) = sealed();
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        unlock(&mut s, b"right").unwrap();
        let other = grant(&mut s, 8);
        call(&mut s, other, SYSTEM_LOCK, b"").unwrap();
        assert!(open(&mut s, badge));
        call(&mut s, badge, SYSTEM_LOCK, b"").unwrap();
        assert!(!open(&mut s, badge));
    }

    #[test]
    fn five_wrong_passwords_cost_a_wait_that_grows() {
        let mut gate = Gate::default();
        let mut now = 0;
        for _ in 0..4 {
            gate.try_password(now).unwrap();
        }
        for minutes in [1, 2, 4, 8, 16, 32, 60, 60] {
            gate.try_password(now).unwrap();
            now += minutes * 60 * SECOND - 1;
            assert_eq!(gate.try_password(now), Err(ERR_TRY_LATER));
            now += 1;
        }
        gate.right_password();
        for _ in 0..5 {
            gate.try_password(now).unwrap();
        }
        assert_eq!(gate.try_password(now), Err(ERR_TRY_LATER));
    }

    #[test]
    fn without_encryption_there_is_no_password_and_without_a_clock_no_unlock() {
        let (mut s, badge) = with_grant(Service::new(2048, [7; 32], 1).unwrap());
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(s.unlock_asked(), (true, NEEDS_NOTHING));
        assert_eq!(unlock(&mut s, b"x"), Err(ERR_MALFORMED));
        assert_eq!(unlock(&mut s, b""), Ok(()));
        assert!(open(&mut s, badge));
        assert_eq!(call(&mut s, 0, CHANGES_LIST, b""), Ok(Vec::new()));

        s.set_clock(|| u64::MAX);
        assert!(!open(&mut s, badge));
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(unlock(&mut s, b""), Err(ERR_NOT_FOUND));
    }

    #[test]
    fn a_disk_without_a_password_takes_its_recovery_words() {
        let keys = NewKeys {
            recovery: &[5; 32],
            password: None,
        };
        let d = MemDevice::new(2048);
        let s = Service::create_sealed(d, [9; 32], keys, Box::new(Count(1)), 1).unwrap();
        let (mut s, badge) = with_grant(s);
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        assert_eq!(s.unlock_asked(), (true, NEEDS_WORDS));
        let typed = |key| tfs::words::recovery_words(key).join(" ");
        // Mistakes cost no wait.
        for _ in 0..10 {
            for wrong in ["", "right", "abandon abandon", &typed(&[6; 32])] {
                assert_eq!(unlock(&mut s, wrong.as_bytes()), Err(ERR_WRONG_SECRET));
            }
        }
        assert_eq!(unlock(&mut s, b"\xff"), Err(ERR_WRONG_SECRET));
        assert!(!open(&mut s, badge));
        assert_eq!(unlock(&mut s, typed(&[5; 32]).as_bytes()), Ok(()));
        assert!(open(&mut s, badge));
        assert_eq!(call(&mut s, 0, CHANGES_LIST, b"").unwrap().len(), 16);
    }

    #[test]
    fn with_a_password_the_recovery_words_do_not_unlock() {
        let (mut s, badge) = sealed();
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        let words = tfs::words::recovery_words(&[5; 32]).join(" ");
        assert_eq!(unlock(&mut s, words.as_bytes()), Err(ERR_WRONG_SECRET));
        assert!(!open(&mut s, badge));
    }
}

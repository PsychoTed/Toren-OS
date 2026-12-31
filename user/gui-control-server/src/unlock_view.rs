// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the view behind Ctrl+Alt+Del shows when Files asks to change system files (ADR-0064
//! section 3), and the password typed there. No system calls: those are in `unlock_worker`.
//!
//! The view opens before it is known whether anybody asks. Until then, what is typed counts both
//! as a password and as the shortcut keys of the view, and the answer decides which it was.

use crate::{power_view::TrustedAction, sak::KeyEvent, secure_places::Question};
use core::sync::atomic::{Ordering, compiler_fence};
use toren_keymap::{Key, Keyboard, Layout, Named};

/// The longest password, in bytes (`protocol::MAX_PASSWORD`).
pub const MAX_PASSWORD: usize = 1024;

/// `trusted-unlock-*` messages for a password that did not open the system.
pub const WRONG: &str = "trusted-unlock-wrong";
/// Said instead of `WRONG` where the recovery words are typed.
pub const WRONG_WORDS: &str = "trusted-unlock-wrong-words";
/// And where the code is.
pub const WRONG_CODE: &str = "trusted-plan-wrong";
pub const WAIT: &str = "trusted-unlock-wait";
pub const GONE: &str = "trusted-unlock-gone";
pub const FAILED: &str = "trusted-unlock-failed";

/// What the file service takes for an unlock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Needs {
    /// Only a yes: the disk is not encrypted.
    Yes,
    Password,
    /// The 24 recovery words, on a disk without a password. They show as they are typed, as at startup.
    Words,
    /// The code that the view shows itself (`toren-ask`): it proves that a person has read what is asked.
    Code,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// Nobody asks.
    Quiet,
    /// The file service has not said yet.
    Looking,
    /// Files asks.
    Asks(Needs),
    Checking,
}

/// What the field shows of what is typed.
#[derive(Debug, Eq, PartialEq)]
pub enum Shown<'a> {
    /// A dot for each character.
    Dots(usize),
    Text(&'a str),
}

pub struct Prompt {
    phase: Phase,
    /// A `WRONG`… message ID.
    note: Option<&'static str>,
    /// Letters are a password until the view opens again, also when the question is gone.
    typing: bool,
    /// What the last question needed.
    needs: Needs,
    /// The shortcut pressed while `Looking`.
    held: Option<TrustedAction>,
    /// Sees every key, also outside the view: Caps Lock may have been pressed there.
    keyboard: Keyboard,
    text: [u8; MAX_PASSWORD],
    len: usize,
}

impl Prompt {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Quiet,
            note: None,
            typing: false,
            needs: Needs::Yes,
            held: None,
            keyboard: Keyboard::new(Layout::Us),
            text: [0; MAX_PASSWORD],
            len: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// How much there is above the buttons. The field stays while the password is tried.
    pub fn question(&self) -> Question {
        match self.phase {
            Phase::Asks(_) | Phase::Checking if self.needs != Needs::Yes => Question::Field,
            Phase::Asks(_) | Phase::Checking => Question::Lines,
            Phase::Quiet if self.note.is_some() => Question::Lines,
            Phase::Quiet | Phase::Looking => Question::None,
        }
    }

    pub fn note(&self) -> Option<&'static str> {
        self.note
    }

    /// Whether letters are for the password, so that no shortcut may listen to them.
    pub fn typing(&self) -> bool {
        self.typing
    }

    pub fn caps_lock(&self) -> bool {
        self.keyboard.caps_lock()
    }

    /// Which keys are down, and the locks: this sees every key.
    #[cfg(target_os = "none")]
    pub fn keyboard(&self) -> Keyboard {
        self.keyboard
    }

    pub fn password(&self) -> &[u8] {
        &self.text[..self.len]
    }

    /// How many characters are typed.
    pub fn characters(&self) -> usize {
        self.password()
            .iter()
            .filter(|&&byte| !continues(byte))
            .count()
    }

    /// The end of what is typed, at most `most` characters.
    pub fn tail(&self, most: usize) -> &str {
        let text = core::str::from_utf8(self.password()).unwrap_or("");
        let skip = self.characters().saturating_sub(most);
        let from = text
            .char_indices()
            .nth(skip)
            .map_or(text.len(), |(at, _)| at);
        &text[from..]
    }

    /// What the field shows, where text has room for `most` characters.
    pub fn shown(&self, most: usize) -> Shown<'_> {
        match self.needs {
            Needs::Words | Needs::Code => Shown::Text(self.tail(most)),
            Needs::Yes | Needs::Password => Shown::Dots(self.characters()),
        }
    }

    /// The view opened. `checking`: a password from the last time is still being tried.
    pub fn open(&mut self, checking: bool, layout: Layout) {
        self.close();
        self.keyboard.set_layout(layout);
        self.phase = Phase::Looking;
        self.typing = checking;
    }

    /// The view closed: nothing typed there is left.
    pub fn close(&mut self) {
        self.wipe();
        self.phase = Phase::Quiet;
        self.note = None;
        self.typing = false;
        self.held = None;
    }

    fn wipe(&mut self) {
        wipe(&mut self.text);
        self.len = 0;
    }

    /// Follow a key; in the view it is also typed. Returns whether what shows changed.
    pub fn key(&mut self, event: KeyEvent, in_view: bool) -> bool {
        let caps = self.caps_lock();
        let key = self.keyboard.key(event.scancode, event.pressed);
        let caps_changed = caps != self.caps_lock();
        let takes = matches!(
            self.phase,
            Phase::Looking | Phase::Asks(Needs::Password | Needs::Words | Needs::Code)
        );
        let Some(key) = key.filter(|key| in_view && takes && key.pressed) else {
            return in_view && caps_changed;
        };
        let changed = if key.key == Key::Named(Named::Backspace) {
            self.erase()
        } else {
            key.text.is_some_and(|text| self.add(text))
        };
        if changed {
            self.note = None;
        }
        changed || caps_changed
    }

    fn add(&mut self, character: char) -> bool {
        let mut utf8 = [0; 4];
        let bytes = character.encode_utf8(&mut utf8).as_bytes();
        let end = self.len + bytes.len();
        let words = self.phase == Phase::Asks(Needs::Words);
        let taken = !words || character.is_ascii_alphabetic() || character == ' ';
        let fits = taken && !character.is_control() && end <= MAX_PASSWORD;
        if fits {
            self.text[self.len..end].copy_from_slice(bytes);
            self.len = end;
        }
        wipe(&mut utf8);
        fits
    }

    fn erase(&mut self) -> bool {
        let Some(mut at) = self.len.checked_sub(1) else {
            return false;
        };
        while at > 0 && continues(self.text[at]) {
            at -= 1;
        }
        wipe(&mut self.text[at..self.len]);
        self.len = at;
        true
    }

    /// A shortcut of the view was used. Returns it if it is to be done now.
    pub fn shortcut(&mut self, action: TrustedAction) -> Option<TrustedAction> {
        if self.phase == Phase::Looking && action != TrustedAction::Back {
            self.held = Some(action);
            return None;
        }
        Some(action)
    }

    /// The file service said whether an unlock is asked for, and if so what it
    /// needs. Returns the shortcut that waited for this.
    pub fn looked(&mut self, asks: Option<Needs>) -> Option<TrustedAction> {
        if self.phase != Phase::Looking {
            return None;
        }
        // One key is a shortcut. More are somebody who types a password.
        let held = self
            .held
            .take()
            .filter(|_| asks.is_none() && !self.typing && self.characters() <= 1);
        match asks {
            None => {
                self.wipe();
                self.phase = Phase::Quiet;
            }
            Some(needs) => {
                self.typing |= needs != Needs::Yes;
                self.needs = needs;
                self.phase = Phase::Asks(needs);
                if needs == Needs::Yes {
                    self.wipe();
                }
            }
        }
        held
    }

    /// The user says yes. Returns whether there is something to try: [`Self::password`], which
    /// the caller hands on before [`Self::submitted`].
    pub fn may_submit(&self) -> bool {
        match self.phase {
            Phase::Asks(needs) => needs == Needs::Yes || self.len != 0,
            _ => false,
        }
    }

    pub fn submitted(&mut self) {
        // One mistyped word of 24 is put right, and not all of them typed again. The view wipes them when it closes.
        if self.phase != Phase::Asks(Needs::Words) {
            self.wipe();
        }
        self.note = None;
        self.phase = Phase::Checking;
    }

    /// Something is asked that cannot be shown here.
    pub fn cannot_ask(&mut self, why: &'static str) {
        if self.phase == Phase::Quiet {
            self.note = Some(why);
        }
    }

    /// The password did not open the system.
    pub fn refused(&mut self, why: &'static str) {
        if self.phase == Phase::Checking {
            self.note = Some(match why {
                WRONG if self.needs == Needs::Words => WRONG_WORDS,
                WRONG if self.needs == Needs::Code => WRONG_CODE,
                _ => why,
            });
            self.phase = if why == GONE {
                Phase::Quiet
            } else {
                Phase::Asks(self.needs)
            };
        }
    }
}

/// Clear what was typed, also where the compiler sees that nobody reads it again. The `zeroize`
/// crate does this elsewhere, but its build for the whole of `user/` wants a heap, and the
/// compositor has none.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: a valid byte that this reference may write.
        unsafe { core::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

fn continues(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

#[cfg(test)]
mod tests {
    use super::*;
    use libtoren::PowerAction;

    const OFF: TrustedAction = TrustedAction::Power(PowerAction::PowerOff);

    fn opened(layout: Layout) -> Prompt {
        let mut prompt = Prompt::new();
        prompt.open(false, layout);
        prompt
    }

    fn tap(prompt: &mut Prompt, scancodes: &[u16]) {
        for &scancode in scancodes {
            for pressed in [true, false] {
                prompt.key(KeyEvent { scancode, pressed }, true);
            }
        }
    }

    #[test]
    fn a_password_is_typed_in_the_users_layout_and_erased_by_the_character() {
        let mut prompt = opened(Layout::Swedish);
        assert_eq!(prompt.question(), Question::None);
        assert_eq!(prompt.looked(Some(Needs::Password)), None);
        assert_eq!(prompt.question(), Question::Field);
        assert!(!prompt.may_submit());
        tap(&mut prompt, &[0x1e, 0x27, 0x1a]); // a ö å
        assert_eq!(prompt.password(), "aöå".as_bytes());
        assert_eq!(prompt.characters(), 3);
        assert_eq!(prompt.shown(1), Shown::Dots(3));
        tap(&mut prompt, &[0x0e]);
        assert_eq!(prompt.password(), "aö".as_bytes());
        assert!(prompt.may_submit());
        prompt.submitted();
        assert_eq!(prompt.phase(), Phase::Checking);
        assert_eq!(prompt.question(), Question::Field);
        assert!(prompt.text.iter().all(|&byte| byte == 0));
        // Nothing is typed while the last one is tried.
        tap(&mut prompt, &[0x1e]);
        assert_eq!(prompt.password(), b"");
        prompt.refused(WRONG);
        assert_eq!(
            (prompt.phase(), prompt.note()),
            (Phase::Asks(Needs::Password), Some(WRONG))
        );
        tap(&mut prompt, &[0x1e]);
        assert_eq!(prompt.note(), None);
    }

    #[test]
    fn caps_lock_counts_from_before_the_view() {
        let mut prompt = Prompt::new();
        for pressed in [true, false] {
            let caps = KeyEvent {
                scancode: 0x3a,
                pressed,
            };
            assert!(!prompt.key(caps, false));
        }
        prompt.open(false, Layout::Us);
        prompt.looked(Some(Needs::Password));
        assert!(prompt.caps_lock());
        tap(&mut prompt, &[0x1e]);
        assert_eq!(prompt.password(), b"A");
    }

    #[test]
    fn letters_typed_early_are_a_password_if_files_asks_and_a_shortcut_if_not() {
        let mut prompt = opened(Layout::Us);
        tap(&mut prompt, &[0x19]);
        assert_eq!(prompt.shortcut(OFF), None);
        assert_eq!(prompt.looked(None), Some(OFF));
        assert_eq!(prompt.password(), b"");

        let mut prompt = opened(Layout::Us);
        tap(&mut prompt, &[0x19]);
        assert_eq!(prompt.shortcut(OFF), None);
        assert_eq!(prompt.looked(Some(Needs::Password)), None);
        assert_eq!(prompt.password(), b"p");

        // Half a password when nobody asks any more must not turn the computer off.
        let mut prompt = opened(Layout::Us);
        tap(&mut prompt, &[0x1e, 0x19]);
        assert_eq!(prompt.shortcut(OFF), None);
        assert_eq!(prompt.looked(None), None);
    }

    #[test]
    fn letters_stay_no_shortcuts_when_the_question_is_gone() {
        let mut prompt = opened(Layout::Us);
        prompt.looked(Some(Needs::Password));
        tap(&mut prompt, &[0x1e]);
        prompt.submitted();
        prompt.refused(GONE);
        assert_eq!((prompt.phase(), prompt.typing()), (Phase::Quiet, true));
        assert_eq!(prompt.question(), Question::Lines);
        prompt.open(false, Layout::Us);
        assert!(!prompt.typing());
        // Unless the last password is still being tried.
        prompt.open(true, Layout::Us);
        tap(&mut prompt, &[0x19]);
        assert_eq!(prompt.shortcut(OFF), None);
        assert_eq!(prompt.looked(None), None);
    }

    #[test]
    fn a_disk_without_a_password_takes_a_yes() {
        let mut prompt = opened(Layout::Us);
        tap(&mut prompt, &[0x1e]);
        prompt.looked(Some(Needs::Yes));
        assert_eq!((prompt.password(), prompt.typing()), (&b""[..], false));
        assert!(prompt.may_submit());
        assert_eq!(prompt.question(), Question::Lines);
        prompt.submitted();
        prompt.refused(FAILED);
        assert_eq!(prompt.phase(), Phase::Asks(Needs::Yes));
    }

    #[test]
    fn recovery_words_are_letters_and_spaces_and_their_end_shows() {
        let mut prompt = opened(Layout::Us);
        prompt.looked(Some(Needs::Words));
        assert!(prompt.typing() && !prompt.may_submit());
        tap(&mut prompt, &[0x1e, 0x02, 0x39, 0x30]); // a 1 space b
        assert_eq!(prompt.password(), b"a b");
        assert_eq!((prompt.tail(48), prompt.tail(2)), ("a b", " b"));
        assert_eq!(prompt.shown(2), Shown::Text(" b"));
        prompt.submitted();
        tap(&mut prompt, &[0x1e]);
        prompt.refused(WRONG);
        assert_eq!(prompt.password(), b"a b");
        assert_eq!(
            (prompt.phase(), prompt.note()),
            (Phase::Asks(Needs::Words), Some(WRONG_WORDS))
        );
        prompt.close();
        assert!(prompt.text.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_code_shows_as_it_is_typed_and_a_wrong_one_is_typed_again() {
        let mut prompt = opened(Layout::Us);
        prompt.looked(Some(Needs::Code));
        assert!(prompt.typing() && !prompt.may_submit());
        assert_eq!(prompt.question(), Question::Field);
        tap(&mut prompt, &[0x1e, 0x02]); // a 1
        assert_eq!(prompt.shown(8), Shown::Text("a1"));
        prompt.submitted();
        prompt.refused(WRONG);
        assert_eq!(
            (prompt.phase(), prompt.note(), prompt.password()),
            (Phase::Asks(Needs::Code), Some(WRONG_CODE), &b""[..])
        );
        prompt.refused(GONE);
        assert_eq!(prompt.note(), Some(WRONG_CODE));
    }

    #[test]
    fn what_has_no_room_is_told_and_not_asked() {
        let mut prompt = opened(Layout::Us);
        prompt.looked(None);
        prompt.cannot_ask(FAILED);
        assert_eq!(prompt.question(), Question::Lines);
        assert!(!prompt.may_submit());
    }

    #[test]
    fn answers_after_the_view_closed_change_nothing() {
        let mut prompt = opened(Layout::Us);
        prompt.close();
        assert_eq!(prompt.looked(Some(Needs::Password)), None);
        prompt.refused(WRONG);
        assert_eq!((prompt.phase(), prompt.note()), (Phase::Quiet, None));
    }

    #[test]
    fn every_line_fits_the_panel() {
        const INSIDE: u32 = crate::secure_places::INSIDE;
        for id in ["trusted-unlock-ask", "trusted-unlock-checking", GONE] {
            for text in crate::i18n::all(id) {
                assert_ne!(text, id);
                let needs = crate::vector::width(text, crate::vector::TITLE);
                assert!(needs <= INSIDE, "{text}");
            }
        }
        for id in [
            "trusted-unlock-password",
            "trusted-unlock-words",
            "trusted-unlock-confirm",
            "trusted-unlock-caps",
            WRONG,
            WRONG_WORDS,
            WAIT,
            FAILED,
        ] {
            for text in crate::i18n::all(id) {
                assert_ne!(text, id);
                assert!(text.chars().count() as u32 * 8 <= INSIDE, "{text}");
            }
        }
    }

    #[test]
    fn a_full_buffer_takes_no_half_characters() {
        let mut prompt = opened(Layout::Swedish);
        for _ in 0..MAX_PASSWORD - 1 {
            assert!(prompt.add('x'));
        }
        assert!(!prompt.add('ö'));
        assert!(prompt.add('x'));
        assert!(!prompt.add('x'));
    }
}

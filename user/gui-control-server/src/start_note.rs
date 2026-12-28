// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the desktop says while an installed app starts, until its first window is there.
//!
//! Most apps are quicker than [`QUIET_NS`], and then it says nothing. The first Windows program waits for Wine to make its
//! `C:`, which takes about a minute, and it says that at once.
//!
//! Pure state, without drawing.
#![forbid(unsafe_code)]

use toren_gui_proto::installed::Name;

/// A start that takes no longer than this needs no word.
const QUIET_NS: u64 = 2_000_000_000;
/// An app that has shown nothing after this long may have no window at all.
const LAST_NS: u64 = 600_000_000_000;
/// The first Windows program comes for certain, or ends, but Wine's work takes long on a slow computer.
const LAST_FIRST_NS: u64 = 3_600_000_000_000;

/// Which message shows, for the app with which ticket.
pub type Message = (u64, &'static str);

#[derive(Default)]
pub struct StartNote(Option<Start>);

struct Start {
    ticket: u64,
    name: Name,
    /// When to say it, and when to stop.
    from: u64,
    until: u64,
    is_first: bool,
}

impl StartNote {
    /// The user started the app whose windows come with this ticket. Only the newest start counts.
    pub fn start(&mut self, ticket: u64, name: Name, now: u64) {
        self.0 = Some(Start {
            ticket,
            name,
            from: now.saturating_add(QUIET_NS),
            until: now.saturating_add(LAST_NS),
            is_first: false,
        });
    }

    /// It is the first Windows program, which has to wait.
    pub fn is_first(&mut self, ticket: u64) {
        if let Some(start) = self.0.as_mut().filter(|start| start.ticket == ticket) {
            start.until = start.from.saturating_add(LAST_FIRST_NS);
            (start.from, start.is_first) = (0, true);
        }
    }

    /// The app ran since before, without a window: the next one comes with its older ticket. `None` if there is nothing to
    /// wait for.
    pub fn passed(&mut self, older: Option<u64>) {
        match (&mut self.0, older) {
            (Some(start), Some(older)) => start.ticket = older,
            _ => self.0 = None,
        }
    }

    /// The app has a window now, has ended, or did not start.
    pub fn over(&mut self, ticket: u64) {
        self.0.take_if(|start| start.ticket == ticket);
    }

    /// What to say now.
    pub fn message(&self, now: u64) -> Option<Message> {
        let start = self.0.as_ref()?;
        let id = match start.is_first {
            true => "linux-file-first",
            false => "linux-app-starting",
        };
        (start.from..start.until)
            .contains(&now)
            .then_some((start.ticket, id))
    }

    pub fn name(&self) -> Name {
        self.0.as_ref().map_or(Name::EMPTY, |start| start.name)
    }

    /// When [`StartNote::message`] has another answer.
    pub fn deadline(&self, now: u64) -> Option<u64> {
        let start = self.0.as_ref()?;
        [start.from, start.until].into_iter().find(|&at| now < at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> StartNote {
        let mut note = StartNote::default();
        note.start(7, Name::clean("Notepad++").unwrap(), 10);
        note
    }

    #[test]
    fn a_quick_app_starts_without_a_word() {
        let mut note = started();
        assert_eq!(note.message(QUIET_NS), None);
        assert_eq!(note.deadline(QUIET_NS), Some(10 + QUIET_NS));
        note.over(7);
        assert_eq!(note.message(10 + QUIET_NS), None);
        assert_eq!(note.deadline(QUIET_NS), None);
    }

    #[test]
    fn a_slow_one_is_named_until_it_has_a_window() {
        let mut note = started();
        assert_eq!(note.message(10 + QUIET_NS), Some((7, "linux-app-starting")));
        assert_eq!(note.name().as_str(), "Notepad++");
        // Another app's window says nothing about this one.
        note.over(6);
        assert!(note.message(LAST_NS).is_some());
        note.over(7);
        assert_eq!(note.message(LAST_NS), None);
    }

    #[test]
    fn the_first_windows_program_says_so_at_once() {
        let mut note = started();
        note.is_first(6);
        assert_eq!(note.message(11), None);
        note.is_first(7);
        assert_eq!(note.message(11), Some((7, "linux-file-first")));
        // It has more time than others.
        assert!(note.message(10 + LAST_NS).is_some());
        assert_eq!(note.message(10 + QUIET_NS + LAST_FIRST_NS), None);
    }

    #[test]
    fn one_that_ran_before_is_waited_for_by_its_older_ticket() {
        let mut note = started();
        note.passed(Some(3));
        note.over(7);
        assert!(note.message(LAST_NS).is_some());
        note.over(3);
        assert_eq!(note.message(LAST_NS), None);
        // One that has a window needs no word.
        let mut note = started();
        note.passed(None);
        assert_eq!(note.message(LAST_NS), None);
    }

    #[test]
    fn an_app_without_windows_is_not_waited_for_for_ever() {
        let note = started();
        assert_eq!(note.deadline(10 + QUIET_NS), Some(10 + LAST_NS));
        assert_eq!(note.message(10 + LAST_NS), None);
        assert_eq!(note.deadline(10 + LAST_NS), None);
    }

    #[test]
    fn the_messages_are_in_every_language() {
        for file in [
            include_str!("../i18n/en.ftl"),
            include_str!("../i18n/sv.ftl"),
            include_str!("../i18n/de.ftl"),
            include_str!("../i18n/fr.ftl"),
        ] {
            for id in ["linux-app-starting", "linux-file-first"] {
                assert!(file.lines().any(|l| l.starts_with(&format!("{id} ="))));
            }
        }
    }
}

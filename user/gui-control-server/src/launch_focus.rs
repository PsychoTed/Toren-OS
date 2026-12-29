// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app the user just started gets the keyboard with its first frame.
//!
//! No program can take the focus by itself (ADR-0019 section 4). A start from
//! the Apps menu or the dock is the user's own action, so it leaves one right
//! to the focus, for that app's window only. The right is gone once used, and
//! also as soon as the user does something else: clicks, switches window or
//! types into the window that has the focus. An app that is slow to start can
//! therefore not take the keys in the middle of a word or a password.
//!
//! A command that the user types in a terminal window is a start too
//! (ADR-0055). The compositor sees the Enter, and the terminal's shell asks
//! for the command's ticket: the badge of the endpoint through which the
//! command asks for its windows. They get the focus as they come until the
//! user does something, so a program may show a splash screen first.
//!
//! After that the command's windows pass the focus on among themselves: a new
//! one gets it from another one that has it, or that had it when it closed.
//! So the next question of an installer hears the keys, not the terminal.

use crate::slots::{NoRoom, Slots};

/// How soon after the Enter the shell has read it. A shell that was busy
/// and reads later gets no right: the line may be an old one.
const READ_NS: u64 = 1_000_000_000;

/// Who has the right to the focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Right {
    #[default]
    None,
    /// The user started an app; its window has no slot yet.
    Starting,
    /// The last thing the user did was to press Enter in the window in
    /// `slot`, at `at`.
    Entered { slot: usize, at: u64 },
    /// The command with this ticket was started, and the user has done
    /// nothing since.
    Command {
        ticket: u64,
        /// `None`: it was started from the Apps menu.
        terminal: Option<usize>,
    },
    /// The app is connected in this slot and has not drawn yet.
    Connected(usize),
}

#[derive(Debug, Default)]
pub struct LaunchFocus {
    right: Right,
    /// The windows of the command that has the right, by slot, that have not
    /// drawn yet.
    waiting: Slots<bool>,
}

impl LaunchFocus {
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.waiting.make_room(windows)
    }

    /// The user started an app. Only the newest start counts.
    pub fn start(&mut self) {
        self.right = Right::Starting;
    }

    /// A key was pressed at `at`, for the window with the focus in `focus`:
    /// the user types on. With none, a started app hears the key.
    pub fn pressed(&mut self, focus: Option<usize>, enter: bool, at: u64) {
        self.right = match (focus, self.right) {
            (Some(slot), _) if enter => Right::Entered { slot, at },
            (None, right @ (Right::Starting | Right::Connected(_))) => right,
            _ => Right::None,
        };
    }

    /// A shell starts a command that ends with an Enter it read at `read`.
    /// `terminal` is the focused window, if it is a terminal's. One Enter
    /// starts one command.
    pub fn command(&mut self, ticket: u64, terminal: Option<usize>, read: u64) {
        if let Right::Entered { slot, at } = self.right
            && terminal == Some(slot)
            && read.checked_sub(at).is_some_and(|late| late <= READ_NS)
        {
            self.give(ticket, Some(slot));
        }
    }

    /// The user started an installed app, whose windows come as those of a command with this ticket.
    pub fn installed(&mut self, ticket: u64) {
        self.give(ticket, None);
    }

    fn give(&mut self, ticket: u64, terminal: Option<usize>) {
        self.right = Right::Command { ticket, terminal };
        self.waiting.fill(false);
    }

    /// The command with this ticket opens a window in `slot`. If it is to
    /// get the focus, the terminal that gets it back afterwards.
    pub fn opened(&mut self, by: u64, slot: usize) -> Option<usize> {
        match self.right {
            Right::Command { ticket, terminal } if ticket == by => {
                self.waiting[slot] = true;
                terminal
            }
            _ => None,
        }
    }

    /// The window in `slot` closed while it had the focus: the next one of
    /// its command gets it, until the user does something. `terminal` is
    /// what `opened` answered for the window. An app that the user has
    /// started since keeps its right.
    pub fn passed_on(&mut self, slot: usize, windows: &CommandWindows, terminal: Option<usize>) {
        if matches!(self.right, Right::Starting | Right::Connected(_)) {
            return;
        }
        if let Some(ticket) = windows.ticket(slot) {
            self.right = Right::Command { ticket, terminal };
            for (other, waits) in self.waiting.iter_mut().enumerate() {
                *waits = other != slot && windows.waits(other, ticket);
            }
        }
    }

    /// The app behind the newest start got its slot.
    pub fn connected(&mut self, slot: usize) {
        if self.right == Right::Starting {
            self.right = Right::Connected(slot);
        }
    }

    /// The user turned to something else, or the start failed.
    pub fn cancel(&mut self) {
        self.right = Right::None;
    }

    /// The window in `slot` is gone, or no longer waits for its first frame.
    pub fn closed(&mut self, slot: usize) {
        if self.right == Right::Connected(slot) {
            self.cancel();
        }
        self.waiting[slot] = false;
    }

    /// The window that hears the keys now: the focused one or, with none,
    /// the started app, so that keys typed before its first frame are not
    /// lost (GUI-081).
    pub fn key_target(&self, focus: Option<usize>) -> Option<usize> {
        focus.or(match self.right {
            Right::Connected(slot) => Some(slot),
            _ => None,
        })
    }

    /// The window in `slot` shows a frame: whether it gets the focus now.
    /// A trusted dialog in front keeps it.
    pub fn first_frame(&mut self, slot: usize, trusted_front: bool) -> bool {
        let started = match self.right {
            Right::Connected(connected) => connected == slot,
            Right::Command { .. } => self.waiting[slot],
            _ => false,
        };
        self.closed(slot);
        started && !trusted_front
    }
}

/// Which command each window is of, by its ticket, and which have drawn.
#[derive(Debug, Default)]
pub struct CommandWindows(Slots<Option<(u64, bool)>>);

impl CommandWindows {
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.0.make_room(windows)
    }

    /// The command with this ticket got `slot` for a window. Ticket 0 is a
    /// shell's own endpoint, which is no command.
    pub fn opened(&mut self, ticket: u64, slot: usize) {
        self.0[slot] = (ticket != 0).then_some((ticket, false));
    }

    /// The window in `slot` shows a frame. The ticket of its command.
    pub fn drawn(&mut self, slot: usize) -> Option<u64> {
        let (ticket, drawn) = self.0[slot].as_mut()?;
        *drawn = true;
        Some(*ticket)
    }

    pub fn closed(&mut self, slot: usize) {
        self.0[slot] = None;
    }

    /// Whether both windows are of the same command.
    pub fn together(&self, one: usize, other: usize) -> bool {
        self.ticket(one).is_some() && self.ticket(one) == self.ticket(other)
    }

    fn ticket(&self, slot: usize) -> Option<u64> {
        self.0[slot].map(|(ticket, _)| ticket)
    }

    /// Whether the window in `slot` is one of the command that has not drawn yet.
    fn waits(&self, slot: usize, ticket: u64) -> bool {
        self.0[slot] == Some((ticket, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With room for windows past the 64 bits of a word.
    fn none() -> LaunchFocus {
        let mut launch = LaunchFocus::default();
        launch.make_room(100).unwrap();
        launch
    }

    fn windows() -> CommandWindows {
        let mut windows = CommandWindows::default();
        windows.make_room(100).unwrap();
        windows
    }

    fn connected(slot: usize) -> LaunchFocus {
        let mut launch = none();
        launch.start();
        launch.connected(slot);
        launch
    }

    #[test]
    fn a_started_app_gets_the_focus_once() {
        let mut launch = connected(2);
        assert!(!launch.first_frame(3, false));
        assert!(launch.first_frame(2, false));
        assert!(!launch.first_frame(2, false));
    }

    #[test]
    fn no_window_gets_the_focus_without_a_start() {
        let mut launch = none();
        launch.connected(2);
        assert!(!launch.first_frame(2, false));
    }

    #[test]
    fn the_user_turning_to_something_else_ends_the_right() {
        let mut launch = connected(2);
        launch.cancel();
        assert!(!launch.first_frame(2, false));
        // Also before the app has its slot.
        launch.start();
        launch.cancel();
        launch.connected(2);
        assert!(!launch.first_frame(2, false));
    }

    #[test]
    fn a_trusted_dialog_in_front_keeps_the_focus() {
        let mut launch = connected(2);
        assert!(!launch.first_frame(2, true));
        // Not later either, when the dialog is gone.
        assert!(!launch.first_frame(2, false));
    }

    #[test]
    fn only_the_newest_start_counts() {
        let mut launch = connected(2);
        launch.start();
        assert!(!launch.first_frame(2, false));
        launch.connected(3);
        launch.closed(2);
        assert!(launch.first_frame(3, false));
    }

    const ENTER: u64 = 5_000_000_000;

    fn entered(slot: usize) -> LaunchFocus {
        let mut launch = none();
        launch.pressed(Some(slot), true, ENTER);
        launch
    }

    /// Whether the command `ticket` has the right now.
    fn holds(launch: &LaunchFocus, ticket: u64) -> bool {
        matches!(launch.right, Right::Command { ticket: t, .. } if t == ticket)
    }

    #[test]
    fn a_typed_commands_windows_get_the_focus_until_the_user_does_something() {
        let mut launch = entered(0);
        launch.command(1, Some(0), ENTER + 1);
        assert_eq!(launch.opened(1, 7), Some(0));
        assert!(!launch.first_frame(6, false));
        assert!(launch.first_frame(7, false));
        assert!(!launch.first_frame(7, false));
        // After a splash screen, the program's own window.
        launch.closed(7);
        assert_eq!(launch.opened(1, 7), Some(0));
        assert!(launch.first_frame(7, false));
        launch.pressed(Some(7), false, ENTER + 9);
        assert_eq!(launch.opened(1, 6), None);
        assert!(!launch.first_frame(6, false));
    }

    #[test]
    fn a_commands_next_window_gets_the_focus_of_the_one_that_closed() {
        let mut windows = windows();
        for (slot, ticket) in [(7, 1), (6, 1), (5, 2), (4, 0)] {
            windows.opened(ticket, slot);
        }
        windows.drawn(7);
        // The user pressed Enter in it, and that closed it. Another window
        // had not drawn yet, and a third one comes later.
        let mut launch = entered(7);
        launch.passed_on(7, &windows, Some(0));
        windows.closed(7);
        assert!(!launch.first_frame(5, false));
        assert_eq!(launch.opened(2, 3), None);
        assert!(launch.first_frame(6, false));
        assert_eq!(launch.opened(1, 7), Some(0));
        // The user types on in the terminal first.
        launch.pressed(Some(0), false, ENTER + 9);
        assert!(!launch.first_frame(7, false));
        // Not from a window that is no command's.
        for slot in [4, 2] {
            launch.passed_on(slot, &windows, Some(0));
            assert_eq!(launch.right, Right::None);
        }
        // An app that the user has started since comes first.
        let mut starting = none();
        starting.start();
        for mut started in [starting, connected(2)] {
            started.passed_on(6, &windows, Some(0));
            assert!(!holds(&started, 1));
        }
    }

    #[test]
    fn a_window_far_up_among_many_is_not_taken_for_another() {
        let mut launch = none();
        launch.installed(3);
        launch.opened(3, 70);
        assert!(!launch.first_frame(6, false));
        assert!(launch.first_frame(70, false));
    }

    #[test]
    fn windows_of_one_command_belong_together() {
        let mut windows = windows();
        for (slot, ticket) in [(7, 1), (6, 1), (5, 2), (4, 0), (3, 0)] {
            windows.opened(ticket, slot);
        }
        assert!(windows.together(7, 6));
        for (one, other) in [(7, 5), (4, 3), (1, 2), (7, 0)] {
            assert!(!windows.together(one, other));
        }
        windows.closed(6);
        assert!(!windows.together(7, 6));
    }

    #[test]
    fn an_installed_app_gets_the_focus_and_no_terminal_gets_it_back() {
        let mut launch = none();
        launch.installed(3);
        assert_eq!(launch.opened(3, 7), None);
        assert!(launch.first_frame(7, false));
        // The user turned to something else while it started.
        launch.installed(4);
        launch.cancel();
        launch.opened(4, 6);
        assert!(!launch.first_frame(6, false));
    }

    #[test]
    fn typing_on_after_the_command_ends_the_right() {
        // An Enter too: it is a new line, for another command. And keys
        // that no window hears.
        for (focus, enter) in [(Some(0), false), (Some(0), true), (None, false)] {
            let mut launch = entered(0);
            launch.command(1, Some(0), ENTER);
            launch.opened(1, 7);
            launch.pressed(focus, enter, ENTER + 2);
            assert!(!launch.first_frame(7, false));
        }
    }

    #[test]
    fn keys_without_a_focused_window_leave_a_started_app_its_right() {
        let mut launch = connected(2);
        launch.pressed(None, true, ENTER);
        assert!(launch.first_frame(2, false));
    }

    #[test]
    fn a_command_needs_the_enter_that_started_it() {
        let refused = |mut launch: LaunchFocus, terminal, read| {
            launch.command(1, terminal, read);
            !holds(&launch, 1)
        };
        assert!(!refused(entered(0), Some(0), ENTER + READ_NS));
        // Read before that Enter, or long after it: another terminal's.
        assert!(refused(entered(0), Some(0), ENTER - 1));
        assert!(refused(entered(0), Some(0), ENTER + READ_NS + 1));
        // Another window has the focus now, or one without a shell.
        assert!(refused(entered(0), Some(1), ENTER));
        assert!(refused(entered(0), None, ENTER));
        // The last key was another, or there was none.
        let mut other = entered(0);
        other.pressed(Some(0), false, ENTER);
        assert!(refused(other, Some(0), ENTER));
        assert!(refused(none(), Some(0), ENTER));
        // One Enter, one command.
        let mut launch = entered(0);
        launch.command(1, Some(0), ENTER);
        launch.command(2, Some(0), ENTER);
        assert!(holds(&launch, 1));
    }

    #[test]
    fn another_command_cannot_use_the_right() {
        let mut launch = entered(0);
        launch.command(2, Some(0), ENTER);
        assert_eq!(launch.opened(1, 7), None);
        assert_eq!(launch.opened(0, 7), None);
        assert!(!launch.first_frame(7, false));
        launch.opened(2, 6);
        assert!(launch.first_frame(6, false));
    }

    #[test]
    fn a_window_that_closed_before_its_first_frame_leaves_nothing() {
        let mut launch = connected(2);
        launch.closed(2);
        assert_eq!(launch.right, Right::None);
    }

    #[test]
    fn keys_before_the_first_frame_reach_the_started_app() {
        assert_eq!(connected(2).key_target(None), Some(2));
        // A focused window always wins.
        assert_eq!(connected(2).key_target(Some(3)), Some(3));
        // No app connected yet, or none started: nothing to type into.
        let mut launch = none();
        assert_eq!(launch.key_target(None), None);
        launch.start();
        assert_eq!(launch.key_target(None), None);
    }
}

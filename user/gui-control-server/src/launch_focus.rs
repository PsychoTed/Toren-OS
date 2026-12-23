// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app the user just started gets the keyboard with its first frame.
//!
//! No program can take the focus by itself (ADR-0019 section 4). A start from
//! the Apps menu or the dock is the user's own action, so it leaves one right
//! to the focus, for that app's window only. The right is gone once used, and
//! also as soon as the user does something else: clicks, switches window or
//! types into the window that has the focus. An app that is slow to start can
//! therefore not take the keys in the middle of a word or a password.

#[derive(Debug, Default, PartialEq, Eq)]
pub enum LaunchFocus {
    #[default]
    None,
    /// The user started an app; its window has no slot yet.
    Starting,
    /// The app is connected in this slot and has not drawn yet.
    Connected(usize),
}

impl LaunchFocus {
    /// The user started an app. Only the newest start counts.
    pub fn start(&mut self) {
        *self = Self::Starting;
    }

    /// The app behind the newest start got its slot.
    pub fn connected(&mut self, slot: usize) {
        if *self == Self::Starting {
            *self = Self::Connected(slot);
        }
    }

    /// The user turned to something else, or the start failed.
    pub fn cancel(&mut self) {
        *self = Self::None;
    }

    /// The window in `slot` is gone.
    pub fn closed(&mut self, slot: usize) {
        if *self == Self::Connected(slot) {
            self.cancel();
        }
    }

    /// The window that hears the keys now: the focused one or, with none,
    /// the started app, so that keys typed before its first frame are not
    /// lost (GUI-081).
    pub fn key_target(&self, focus: Option<usize>) -> Option<usize> {
        focus.or(match self {
            Self::Connected(slot) => Some(*slot),
            _ => None,
        })
    }

    /// The window in `slot` shows a frame: whether it gets the focus now.
    /// A trusted dialog in front keeps it.
    pub fn first_frame(&mut self, slot: usize, trusted_front: bool) -> bool {
        let started = *self == Self::Connected(slot);
        if started {
            self.cancel();
        }
        started && !trusted_front
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected(slot: usize) -> LaunchFocus {
        let mut launch = LaunchFocus::default();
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
        let mut launch = LaunchFocus::default();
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

    #[test]
    fn a_window_that_closed_before_its_first_frame_leaves_nothing() {
        let mut launch = connected(2);
        launch.closed(2);
        assert_eq!(launch, LaunchFocus::None);
    }

    #[test]
    fn keys_before_the_first_frame_reach_the_started_app() {
        assert_eq!(connected(2).key_target(None), Some(2));
        // A focused window always wins.
        assert_eq!(connected(2).key_target(Some(3)), Some(3));
        // No app connected yet, or none started: nothing to type into.
        let mut launch = LaunchFocus::default();
        assert_eq!(launch.key_target(None), None);
        launch.start();
        assert_eq!(launch.key_target(None), None);
    }
}

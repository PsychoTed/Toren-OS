// SPDX-License-Identifier: MIT OR Apache-2.0
//! Several USB mice as one pointer: motion adds up, a button is down while
//! any mouse holds it, and the kernel gets only changes of that merged
//! state (`pointer_push`, ABI 0.20).

/// Left, right, middle (HID boot mouse bits 0-2).
const BUTTONS: u8 = 7;

#[derive(Debug)]
pub struct Pointer<const SOURCES: usize> {
    held: [u8; SOURCES],
    merged: u8,
}

impl<const SOURCES: usize> Default for Pointer<SOURCES> {
    fn default() -> Self {
        Self {
            held: [0; SOURCES],
            merged: 0,
        }
    }
}

impl<const SOURCES: usize> Pointer<SOURCES> {
    /// Record mouse `source`'s buttons (`None` = it went away). Returns
    /// the merged buttons that changed and the merged state.
    pub fn set(&mut self, source: usize, buttons: Option<u8>) -> (u8, u8) {
        if let Some(held) = self.held.get_mut(source) {
            *held = buttons.unwrap_or(0) & BUTTONS;
        }
        let merged = self.held.iter().fold(0, |all, held| all | held);
        let changed = merged ^ self.merged;
        self.merged = merged;
        (changed, merged)
    }

    pub fn holding(&self, source: usize) -> bool {
        self.held.get(source).is_some_and(|held| *held != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_merge_across_mice() {
        let mut pointer = Pointer::<4>::default();
        assert_eq!(pointer.set(0, Some(1)), (1, 1));
        // A second mouse presses left too: no change; then right.
        assert_eq!(pointer.set(2, Some(1)), (0, 1));
        assert_eq!(pointer.set(2, Some(3)), (2, 3));
        // The first lets go: left still held by the second.
        assert_eq!(pointer.set(0, Some(0)), (0, 3));
        // The second is unplugged: both released.
        assert!(pointer.holding(2));
        assert_eq!(pointer.set(2, None), (3, 0));
        assert!(!pointer.holding(2));
    }

    #[test]
    fn extra_bits_and_bad_sources_are_ignored() {
        let mut pointer = Pointer::<2>::default();
        assert_eq!(pointer.set(0, Some(0xf8)), (0, 0));
        assert_eq!(pointer.set(9, Some(1)), (0, 0));
        assert_eq!(pointer.set(1, Some(0xff)), (7, 7));
    }
}

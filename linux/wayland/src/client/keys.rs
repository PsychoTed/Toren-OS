// SPDX-License-Identifier: MIT OR Apache-2.0

//! The keyboard (`wl_keyboard`). The program gets the keys while one of its windows has the focus, as numbers, with
//! a keymap that says what they mean. It repeats a held key itself.

use super::{Client, DISPLAY, Done, Host, Kind, MAX_OUTPUT, NO_MEMORY, Window, fault};
use crate::wire::event;
use crate::{Layout, keymap};
use alloc::vec::Vec;
use toren_keymap::Keyboard;

/// `wl_keyboard.keymap_format` for XKB's text.
const XKB: u32 = 1;
/// Keys for each second, and milliseconds before the first repetition: as Toren's own windows get them.
const REPEAT: (i32, i32) = (11, 500);
/// More than fingers.
const MAX_HELD: usize = 32;

pub struct Keys {
    keyboard: Keyboard,
    /// The window that gets the keys.
    pub(super) focus: Option<Window>,
    /// The surface of it that the program was told, which can be a menu.
    told: Option<u32>,
    /// evdev's numbers of the keys that are down.
    held: Vec<u32>,
}

impl Keys {
    pub fn new(layout: Layout) -> Keys {
        Keys {
            keyboard: Keyboard::new(layout),
            focus: None,
            told: None,
            held: Vec::new(),
        }
    }
}

impl<H: Host> Client<H> {
    /// The window gets the keys from now on, or not any more.
    pub fn focus(&mut self, host: &mut H, window: Window, focused: bool) {
        if focused == (self.keys.focus == Some(window)) {
            return;
        }
        if let Some(old) = self.keys.focus.take() {
            // The program knows that no key is down any more.
            self.keys.held.clear();
            self.keys.keyboard.reset();
            self.move_keys();
            self.leave_popups(host, old);
        }
        let surface = self.surfaces.get(&window);
        if focused && surface.is_some_and(|surface| surface.shell.is_some()) {
            self.keys.focus = Some(window);
            // Before the keys, as the protocol wants it.
            self.offer_clipboard();
            self.move_keys();
        }
    }

    /// Tell the program if another of its surfaces gets the keys now.
    pub(super) fn move_keys(&mut self) {
        let surface = self.keys.focus.map(|window| self.takes_keys(window));
        if surface == self.keys.told {
            return;
        }
        if let Some(old) = core::mem::replace(&mut self.keys.told, surface) {
            let serial = self.next_serial();
            for keyboard in self.keyboards() {
                event(&mut self.output, keyboard, 2, |e| {
                    e.uint(serial);
                    e.uint(old);
                });
            }
        }
        if let Some(surface) = surface {
            for keyboard in self.keyboards() {
                self.keyboard_enters(keyboard, surface);
            }
        }
    }

    /// The user pressed or released a key while the window had the focus, at `milliseconds` of any clock. `code` is a
    /// scancode of the first set, with 0x100 for those after E0. 0 is for all keys that are down: nobody knows any more.
    pub fn key(&mut self, window: Window, code: u16, pressed: bool, milliseconds: u32) {
        if self.keys.focus != Some(window) {
            return;
        }
        let before = keymap::modifiers(&self.keys.keyboard);
        // Pressed again without a release is the keyboard's own repetition.
        let changed: Vec<u32> = if code == 0 {
            core::mem::take(&mut self.keys.held)
        } else {
            let Some(key) = keymap::key(code) else {
                return;
            };
            let held = &mut self.keys.held;
            let was_held = held.contains(&key);
            if was_held == pressed || pressed && held.len() >= MAX_HELD {
                return;
            }
            if pressed {
                held.push(key);
            } else {
                held.retain(|other| *other != key);
            }
            [key].into()
        };
        self.keys.keyboard.key(code, pressed);
        let after = keymap::modifiers(&self.keys.keyboard);
        // A program that is so far behind has ended, or will be ended.
        if self.output.len() > MAX_OUTPUT {
            return;
        }
        let keyboards = self.keyboards();
        for key in changed {
            let serial = self.next_serial();
            for keyboard in &keyboards {
                event(&mut self.output, *keyboard, 3, |e| {
                    let words = [serial, milliseconds, key, u32::from(pressed && code != 0)];
                    words.into_iter().for_each(|word| e.uint(word));
                });
            }
        }
        if before != after {
            for keyboard in keyboards {
                self.tell_modifiers(keyboard);
            }
        }
    }

    fn keyboards(&self) -> Vec<u32> {
        let objects = self.objects.iter();
        objects
            .filter(|(_, kind)| **kind == Kind::Keyboard)
            .map(|(object, _)| *object)
            .collect()
    }

    fn keyboard_enters(&mut self, keyboard: u32, surface: u32) {
        let serial = self.next_serial();
        let held = &self.keys.held;
        event(&mut self.output, keyboard, 1, |e| {
            e.uint(serial);
            e.uint(surface);
            e.words(held.iter().copied());
        });
        self.tell_modifiers(keyboard);
    }

    fn tell_modifiers(&mut self, keyboard: u32) {
        let serial = self.next_serial();
        let (depressed, locked) = keymap::modifiers(&self.keys.keyboard);
        event(&mut self.output, keyboard, 4, |e| {
            // None is latched, and there is one group of characters.
            let words = [serial, depressed, 0, locked, 0];
            words.into_iter().for_each(|word| e.uint(word));
        });
    }

    pub(super) fn new_keyboard(&mut self, host: &mut H, keyboard: u32, version: u32) -> Done {
        self.add(keyboard, Kind::Keyboard)?;
        let text = keymap::text(self.keys.keyboard.layout());
        let Some(file) = host.text_file(&text) else {
            return fault(DISPLAY, NO_MEMORY, "there is no memory for the keymap");
        };
        self.output_files.push(file);
        // With the zero.
        let size = u32::try_from(text.len()).unwrap_or(0).saturating_add(1);
        event(&mut self.output, keyboard, 0, |e| {
            e.uint(XKB);
            e.uint(size);
        });
        if version >= 4 {
            event(&mut self.output, keyboard, 5, |e| {
                e.int(REPEAT.0);
                e.int(REPEAT.1);
            });
        }
        if let Some(surface) = self.keys.told {
            self.keyboard_enters(keyboard, surface);
        }
        Ok(())
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

//! The library that programs read a keymap with (`libxkbcommon`, MIT, which comes with the package `weston`) finds
//! the same characters in it as Toren's own windows get.

#![cfg(target_os = "linux")]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use toren_keymap::{Keyboard, Layout};
use toren_wayland::keymap;

type Pointer = *mut c_void;

/// The functions of the library that are used here.
struct Xkb {
    context: Pointer,
    keymap_from: unsafe extern "C" fn(Pointer, *const c_char, c_int, c_int) -> Pointer,
    new_state: unsafe extern "C" fn(Pointer) -> Pointer,
    set_modifiers: unsafe extern "C" fn(Pointer, u32, u32, u32, u32, u32, u32) -> c_int,
    character: unsafe extern "C" fn(Pointer, u32) -> u32,
    symbol: unsafe extern "C" fn(Pointer, u32) -> u32,
    symbol_name: unsafe extern "C" fn(u32, *mut c_char, usize) -> c_int,
    is_active: unsafe extern "C" fn(Pointer, *const c_char, c_int) -> c_int,
    repeats: unsafe extern "C" fn(Pointer, u32) -> c_int,
    layout_name: unsafe extern "C" fn(Pointer, u32) -> *const c_char,
}

impl Xkb {
    // The fields have the types.
    #[allow(clippy::missing_transmute_annotations)]
    fn new() -> Xkb {
        // SAFETY: the names are strings that end with a zero, and the types are those of xkbcommon.h.
        unsafe {
            let library = libc::dlopen(c"libxkbcommon.so.0".as_ptr(), libc::RTLD_NOW);
            assert!(
                !library.is_null(),
                "libxkbcommon is missing: sudo apt install weston"
            );
            let find = |name: &CStr| {
                let function = libc::dlsym(library, name.as_ptr());
                assert!(!function.is_null(), "{name:?}");
                function
            };
            let new: unsafe extern "C" fn(c_int) -> Pointer =
                std::mem::transmute(find(c"xkb_context_new"));
            Xkb {
                // Without its own files.
                context: new(1),
                keymap_from: std::mem::transmute(find(c"xkb_keymap_new_from_string")),
                new_state: std::mem::transmute(find(c"xkb_state_new")),
                set_modifiers: std::mem::transmute(find(c"xkb_state_update_mask")),
                character: std::mem::transmute(find(c"xkb_state_key_get_utf32")),
                symbol: std::mem::transmute(find(c"xkb_state_key_get_one_sym")),
                symbol_name: std::mem::transmute(find(c"xkb_keysym_get_name")),
                is_active: std::mem::transmute(find(c"xkb_state_mod_name_is_active")),
                repeats: std::mem::transmute(find(c"xkb_keymap_key_repeats")),
                layout_name: std::mem::transmute(find(c"xkb_keymap_layout_get_name")),
            }
        }
    }
}

/// Scancodes that may do something.
fn codes() -> impl Iterator<Item = u16> {
    (1..0x59).chain(0x101..0x160)
}

#[test]
fn a_key_types_the_same_everywhere() {
    let xkb = Xkb::new();
    for layout in [Layout::Us, Layout::Swedish] {
        let text = CString::new(keymap::text(layout)).unwrap();
        // SAFETY: the text ends with a zero.
        let (map, state) = unsafe {
            let map = (xkb.keymap_from)(xkb.context, text.as_ptr(), 1, 0);
            assert!(!map.is_null(), "the library does not understand the keymap");
            (map, (xkb.new_state)(map))
        };
        // SAFETY: the name is there as long as the keymap, and ends with a zero.
        unsafe {
            let name = (xkb.layout_name)(map, 0);
            assert!(!name.is_null(), "the layout has no name");
            assert_eq!(CStr::from_ptr(name).to_str(), Ok(layout.xkb_name()));
        }
        let mut typed = 0;
        // Shift, the right Alt, Caps Lock, and Num Lock, which is on before.
        for held in 0..16 {
            if held & 2 != 0 && layout == Layout::Us {
                // An ordinary Alt there, which types nothing in Toren's windows. Programs decide for themselves.
                continue;
            }
            let mut keyboard = Keyboard::new(layout);
            for (bit, code) in [0x2a, 0x138, 0x3a, 0x45].into_iter().enumerate() {
                if held & 1 << bit != 0 {
                    keyboard.key(code, true);
                }
            }
            let (depressed, locked) = keymap::modifiers(&keyboard);
            // SAFETY: the state is there.
            unsafe { (xkb.set_modifiers)(state, depressed, 0, locked, 0, 0, 0) };
            for code in codes() {
                if code == 0x4c && held & 8 != 0 {
                    // The 5 on the keypad without Num Lock, which has a name of its own here.
                    continue;
                }
                let ours = keyboard
                    .clone()
                    .key(code, true)
                    .and_then(|event| event.text);
                let theirs = keymap::key(code).and_then(|key| {
                    // SAFETY: the state is there.
                    let c = unsafe { (xkb.character)(state, key + 8) };
                    char::from_u32(c).filter(|c| !c.is_control())
                });
                assert_eq!(
                    ours, theirs,
                    "{layout:?}, scancode {code:#x}, held {held:04b}"
                );
                typed += usize::from(ours.is_some());
            }
        }
        assert!(typed > 400, "{typed}");

        // The keys without a character, and what programs look for by name.
        let name = |code| {
            let mut name = [0; 64];
            // SAFETY: the name is cut to the size of the buffer, and ends with a zero.
            unsafe {
                (xkb.set_modifiers)(state, 0, 0, 0, 0, 0, 0);
                let symbol = (xkb.symbol)(state, keymap::key(code).unwrap() + 8);
                (xkb.symbol_name)(symbol, name.as_mut_ptr(), 64);
                CStr::from_ptr(name.as_ptr()).to_str().unwrap().to_owned()
            }
        };
        let third = match layout {
            Layout::Swedish => "ISO_Level3_Shift",
            _ => "Alt_R",
        };
        for (code, expected) in [
            (0x01, "Escape"),
            (0x0e, "BackSpace"),
            (0x1c, "Return"),
            (0x3b, "F1"),
            (0x58, "F12"),
            (0x47, "KP_Home"),
            (0x147, "Home"),
            (0x148, "Up"),
            (0x149, "Prior"),
            (0x14b, "Left"),
            (0x150, "Down"),
            (0x153, "Delete"),
            (0x15b, "Super_L"),
            (0x15d, "Menu"),
            (0x138, third),
        ] {
            assert_eq!(name(code), expected);
        }
        for (code, modifier) in [
            (0x2a, c"Shift"),
            (0x1d, c"Control"),
            (0x38, c"Mod1"),
            (0x15b, c"Mod4"),
        ] {
            let mut keyboard = Keyboard::new(layout);
            keyboard.key(code, true);
            let (depressed, _) = keymap::modifiers(&keyboard);
            // SAFETY: the state is there, and the name ends with a zero.
            let active = unsafe {
                (xkb.set_modifiers)(state, depressed, 0, 0, 0, 0, 0);
                // Any that has an effect.
                (xkb.is_active)(state, modifier.as_ptr(), 1 << 3)
            };
            assert_eq!(active, 1, "{modifier:?}");
        }
        // SAFETY: the keymap is there.
        let repeats = |code| unsafe { (xkb.repeats)(map, keymap::key(code).unwrap() + 8) };
        assert_eq!(
            [0x1e, 0x148, 0x2a, 0x3a, 0x138].map(repeats),
            [1, 1, 0, 0, 0]
        );
    }
}

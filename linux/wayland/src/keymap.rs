// SPDX-License-Identifier: MIT OR Apache-2.0

//! The keyboard as programs know it: evdev's numbers for the keys, and a keymap in the text format of XKB, which
//! they read with `libxkbcommon`. It is made from Toren's own table of the layout, so that a key types the same in
//! every window, and it needs no other files.

use alloc::string::String;
use core::fmt::Write;
use toren_keymap::{Keyboard, Layout, Modifiers};

/// XKB counts evdev's keys from here.
const FIRST: u16 = 8;

// The bits of the real modifiers, as `wl_keyboard.modifiers` has them.
pub const SHIFT: u32 = 1;
pub const LOCK: u32 = 1 << 1;
pub const CONTROL: u32 = 1 << 2;
/// Alt.
const MOD1: u32 = 1 << 3;
/// Num Lock.
pub const MOD2: u32 = 1 << 4;
/// The key with the logo.
const MOD4: u32 = 1 << 6;
/// The right Alt key where it chooses a third character.
const MOD5: u32 = 1 << 7;

/// Keys with an own number, beside those that evdev took over from the first set of scancodes.
const EXTENDED: [(u16, u16); 21] = [
    (0x11c, 96),
    (0x11d, 97),
    (0x135, 98),
    (0x137, 99),
    (0x138, 100),
    (0x147, 102),
    (0x148, 103),
    (0x149, 104),
    (0x14b, 105),
    (0x14d, 106),
    (0x14f, 107),
    (0x150, 108),
    (0x151, 109),
    (0x152, 110),
    (0x153, 111),
    (0x120, 113),
    (0x12e, 114),
    (0x130, 115),
    (0x15b, 125),
    (0x15c, 126),
    (0x15d, 127),
];

/// Those with the same name in every layout.
const NAMED: [(u16, &str); 47] = [
    (1, "Escape"),
    (14, "BackSpace"),
    (15, "Tab, ISO_Left_Tab"),
    (28, "Return"),
    (29, "Control_L"),
    (42, "Shift_L"),
    (54, "Shift_R"),
    (55, "KP_Multiply"),
    (56, "Alt_L"),
    (58, "Caps_Lock"),
    (59, "F1"),
    (60, "F2"),
    (61, "F3"),
    (62, "F4"),
    (63, "F5"),
    (64, "F6"),
    (65, "F7"),
    (66, "F8"),
    (67, "F9"),
    (68, "F10"),
    (69, "Num_Lock"),
    (70, "Scroll_Lock"),
    (74, "KP_Subtract"),
    (78, "KP_Add"),
    (87, "F11"),
    (88, "F12"),
    (96, "KP_Enter"),
    (97, "Control_R"),
    (98, "KP_Divide"),
    (99, "Print"),
    (102, "Home"),
    (103, "Up"),
    (104, "Prior"),
    (105, "Left"),
    (106, "Right"),
    (107, "End"),
    (108, "Down"),
    (109, "Next"),
    (110, "Insert"),
    (111, "Delete"),
    (113, "XF86AudioMute"),
    (114, "XF86AudioLowerVolume"),
    (115, "XF86AudioRaiseVolume"),
    (119, "Pause"),
    (125, "Super_L"),
    (126, "Super_R"),
    (127, "Menu"),
];

/// The keypad without and with Num Lock.
const KEYPAD: [(u16, &str); 10] = [
    (71, "KP_Home, KP_7"),
    (72, "KP_Up, KP_8"),
    (73, "KP_Prior, KP_9"),
    (75, "KP_Left, KP_4"),
    (76, "KP_Begin, KP_5"),
    (77, "KP_Right, KP_6"),
    (79, "KP_End, KP_1"),
    (80, "KP_Down, KP_2"),
    (81, "KP_Next, KP_3"),
    (82, "KP_Insert, KP_0"),
];

/// evdev's number for a scancode of the first set (0x100 for those after E0).
pub fn key(code: u16) -> Option<u32> {
    let extended = EXTENDED.iter().find(|(from, _)| *from == code);
    match (code, extended) {
        (1..=0x53 | 0x56..=0x58, _) => Some(code.into()),
        (_, Some((_, key))) => Some((*key).into()),
        _ => None,
    }
}

/// The modifiers that are held, and the locks that are on.
pub fn modifiers(keyboard: &Keyboard) -> (u32, u32) {
    let held = keyboard.modifiers();
    let alt_graph = if has_third(keyboard.layout()) {
        MOD5
    } else {
        MOD1
    };
    let mut depressed = 0;
    for (modifier, bit) in [
        (Modifiers::SHIFT, SHIFT),
        (Modifiers::CONTROL, CONTROL),
        (Modifiers::ALT, MOD1),
        (Modifiers::ALT_GRAPH, alt_graph),
        (Modifiers::SUPER, MOD4),
    ] {
        if held.contains(modifier) {
            depressed |= bit;
        }
    }
    let mut locked = 0;
    for (on, bit) in [(keyboard.caps_lock(), LOCK), (keyboard.num_lock(), MOD2)] {
        if on {
            locked |= bit;
        }
    }
    (depressed, locked)
}

/// Whether the right Alt key chooses a third character. In other layouts it is an ordinary Alt.
fn has_third(layout: Layout) -> bool {
    let mut codes = CHARACTERS;
    codes.any(|code| layout.character(code, false, true).is_some())
}

/// The scancodes that can have a character, which are evdev's numbers too.
const CHARACTERS: core::ops::Range<u16> = 2..87;

/// The whole keymap.
pub fn text(layout: Layout) -> String {
    let mut text =
        String::from("xkb_keymap {\nxkb_keycodes \"toren\" {\nminimum = 8;\nmaximum = 255;\n");
    for key in 1..128 {
        let _ = writeln!(text, "<K{key}> = {};", FIRST.saturating_add(key));
    }
    text.push_str(TYPES);
    // Wine looks for the name in the list that `xkeyboard-config` has, and crashes without one.
    let _ = writeln!(text, "name[Group1] = \"{}\";", layout.xkb_name());
    let mut symbols = |key: u16, kind: &str, symbols: &str| {
        let _ = writeln!(text, "key <K{key}> {{ type = \"{kind}\", [ {symbols} ] }};");
    };
    for (key, name) in NAMED {
        let levels = if name.contains(',') {
            "TWO_LEVEL"
        } else {
            "ONE_LEVEL"
        };
        symbols(key, levels, name);
    }
    let third = has_third(layout);
    symbols(
        100,
        "ONE_LEVEL",
        if third { "ISO_Level3_Shift" } else { "Alt_R" },
    );
    for (key, names) in KEYPAD {
        symbols(key, "KEYPAD", names);
    }
    let decimal = match layout.keypad_decimal() {
        ',' => "KP_Delete, KP_Separator",
        _ => "KP_Delete, KP_Decimal",
    };
    symbols(83, "KEYPAD", decimal);
    for code in CHARACTERS {
        let levels = [(false, false), (true, false), (false, true), (true, true)]
            .map(|(shift, third)| layout.character(code, shift, third));
        let [Some(first), ..] = levels else {
            continue;
        };
        // With all four, a key types nothing where the layout has nothing.
        let count = if third { 4 } else { 2 };
        let kind = match (count, first.is_alphabetic()) {
            (2, false) => "TWO_LEVEL",
            (2, true) => "ALPHABETIC",
            (_, false) => "FOUR_LEVEL",
            (_, true) => "FOUR_LEVEL_SEMIALPHABETIC",
        };
        let mut names = String::new();
        for (i, level) in levels.iter().take(count).enumerate() {
            let comma = if i > 0 { ", " } else { "" };
            let _ = match level {
                Some(c) => write!(names, "{comma}U{:04X}", u32::from(*c)),
                None => write!(names, "{comma}NoSymbol"),
            };
        }
        symbols(code, kind, &names);
    }
    text.push_str("modifier_map Shift { <K42>, <K54> };\nmodifier_map Lock { <K58> };\n");
    text.push_str("modifier_map Control { <K29>, <K97> };\nmodifier_map Mod2 { <K69> };\n");
    text.push_str("modifier_map Mod4 { <K125>, <K126> };\n");
    text.push_str(if third {
        "modifier_map Mod1 { <K56> };\nmodifier_map Mod5 { <K100> };\n"
    } else {
        "modifier_map Mod1 { <K56>, <K100> };\n"
    });
    text.push_str("};\n};\n");
    text
}

/// From the end of the keys to the start of the symbols: which modifiers choose which character of a key. The names
/// are the usual ones, because some programs look for them.
const TYPES: &str = r#"};
xkb_types "toren" {
virtual_modifiers NumLock, Alt, LevelThree, Super, Meta;
type "ONE_LEVEL" { modifiers = none; level_name[Level1] = "Any"; };
type "TWO_LEVEL" { modifiers = Shift; map[Shift] = Level2;
level_name[Level1] = "Base"; level_name[Level2] = "Shift"; };
type "ALPHABETIC" { modifiers = Shift+Lock; map[Shift] = Level2; map[Lock] = Level2;
level_name[Level1] = "Base"; level_name[Level2] = "Caps"; };
type "KEYPAD" { modifiers = NumLock; map[NumLock] = Level2;
level_name[Level1] = "Base"; level_name[Level2] = "Number"; };
type "FOUR_LEVEL" { modifiers = Shift+LevelThree; map[Shift] = Level2; map[LevelThree] = Level3;
map[Shift+LevelThree] = Level4; level_name[Level1] = "Base"; level_name[Level2] = "Shift";
level_name[Level3] = "Alt Base"; level_name[Level4] = "Shift Alt"; };
type "FOUR_LEVEL_SEMIALPHABETIC" { modifiers = Shift+Lock+LevelThree; map[Shift] = Level2; map[Lock] = Level2;
map[LevelThree] = Level3; map[Shift+LevelThree] = Level4; map[Lock+LevelThree] = Level3;
map[Shift+Lock+LevelThree] = Level4; level_name[Level1] = "Base"; level_name[Level2] = "Shift";
level_name[Level3] = "Alt Base"; level_name[Level4] = "Shift Alt"; };
};
xkb_compatibility "toren" {
virtual_modifiers NumLock, Alt, LevelThree, Super, Meta;
interpret.useModMapMods = AnyLevel;
interpret.repeat = False;
interpret Shift_L+AnyOf(all) { action = SetMods(modifiers = Shift); };
interpret Shift_R+AnyOf(all) { action = SetMods(modifiers = Shift); };
interpret Control_L+AnyOf(all) { action = SetMods(modifiers = Control); };
interpret Control_R+AnyOf(all) { action = SetMods(modifiers = Control); };
interpret Caps_Lock+AnyOf(all) { action = LockMods(modifiers = Lock); };
interpret Num_Lock+AnyOf(all) { virtualModifier = NumLock; action = LockMods(modifiers = NumLock); };
interpret Alt_L+AnyOf(all) { virtualModifier = Alt; action = SetMods(modifiers = Alt); };
interpret Alt_R+AnyOf(all) { virtualModifier = Alt; action = SetMods(modifiers = Alt); };
interpret Super_L+AnyOf(all) { virtualModifier = Super; action = SetMods(modifiers = Super); };
interpret Super_R+AnyOf(all) { virtualModifier = Super; action = SetMods(modifiers = Super); };
interpret ISO_Level3_Shift+AnyOf(all) { virtualModifier = LevelThree; action = SetMods(modifiers = LevelThree); };
};
xkb_symbols "toren" {
"#;

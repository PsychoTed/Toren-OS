// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calculator in the toolkit without a window: clicks, keys, the
//! semantic tree and a live language switch, with the real Fluent files.

use crate::calc::Calculator;
use alloc::string::String;
use alloc::vec::Vec;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};

const SIZE: Size = Size {
    width: 320,
    height: 400,
};

fn ui(language: &str, keyboard: Layout) -> Ui<Calculator> {
    Ui::new(
        Calculator::default(),
        Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap()
}

fn status(ui: &Ui<Calculator>) -> String {
    let nodes = ui.semantics();
    let mut statuses = nodes.iter().filter(|n| n.role == SemanticRole::Status);
    let status = statuses.next().expect("one status line").name.clone();
    assert!(statuses.next().is_none());
    status
}

fn click(ui: &mut Ui<Calculator>, name: &str) {
    let nodes = ui.semantics();
    let target = nodes
        .iter()
        .find(|n| n.role == SemanticRole::Button && n.name == name)
        .unwrap_or_else(|| panic!("no button {name:?}"));
    let (x, y) = (
        (target.bounds.x + target.bounds.width / 2) as i32,
        (target.bounds.y + target.bounds.height / 2) as i32,
    );
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn tap(ui: &mut Ui<Calculator>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

#[test]
fn clicking_seven_plus_five_equals_shows_twelve() {
    let mut ui = ui("en", Layout::Us);
    assert_eq!(ui.title(), "Calculator");
    assert_eq!(status(&ui), "0");
    for name in ["7", "+", "5", "="] {
        click(&mut ui, name);
    }
    assert_eq!(status(&ui), "12");
}

#[test]
fn every_button_is_on_screen_and_distinct() {
    let ui = ui("en", Layout::Us);
    let buttons: Vec<_> = ui
        .semantics()
        .into_iter()
        .filter(|n| n.role == SemanticRole::Button)
        .collect();
    assert_eq!(buttons.len(), 20);
    for (i, a) in buttons.iter().enumerate() {
        assert!(a.bounds.width > 0 && a.bounds.height > 0, "{}", a.name);
        assert!(a.bounds.x + a.bounds.width <= SIZE.width as u32);
        assert!(
            a.bounds.y + a.bounds.height <= SIZE.height as u32,
            "{}",
            a.name
        );
        for b in &buttons[i + 1..] {
            assert_ne!(a.name, b.name);
            let apart = a.bounds.x + a.bounds.width <= b.bounds.x
                || b.bounds.x + b.bounds.width <= a.bounds.x
                || a.bounds.y + a.bounds.height <= b.bounds.y
                || b.bounds.y + b.bounds.height <= a.bounds.y;
            assert!(apart, "{} overlaps {}", a.name, b.name);
        }
    }
}

#[test]
fn keyboard_and_keypad_on_a_swedish_layout() {
    let mut ui = ui("sv", Layout::Swedish);
    // Keypad 1, keypad decimal (`,` on Swedish), keypad 5, keypad *, 4,
    // keypad Enter: 1,5 × 4 = 6.
    for code in [0x4f, 0x53, 0x4c, 0x37, 0x4b, 0x11c] {
        tap(&mut ui, code);
    }
    assert_eq!(status(&ui), "6");
    // Main keys: 2 , 5 then Escape clears.
    for code in [0x03, 0x33, 0x06] {
        tap(&mut ui, code);
    }
    assert_eq!(status(&ui), "2,5");
    tap(&mut ui, 0x01);
    assert_eq!(status(&ui), "0");
}

#[test]
fn language_switch_relabels_the_window_live() {
    let mut ui = ui("en", Layout::Us);
    for name in ["1", ".", "5"] {
        click(&mut ui, name);
    }
    assert_eq!(status(&ui), "1.5");
    ui.set_language("sv").unwrap();
    assert_eq!(ui.title(), "Kalkylator");
    assert_eq!(status(&ui), "1,5");
    let names: Vec<String> = ui.semantics().into_iter().map(|n| n.name).collect();
    assert!(names.iter().any(|n| n == ","), "decimal key shows a comma");
    assert!(!names.iter().any(|n| n == "."));
    click(&mut ui, "\u{f7}");
    click(&mut ui, "0");
    click(&mut ui, "=");
    assert_eq!(status(&ui), "Kan inte dela med noll");
    ui.set_language("de").unwrap();
    assert_eq!(ui.title(), "Rechner");
    ui.set_language("fr").unwrap();
    assert_eq!(status(&ui), "Division par zéro impossible");
    // An unknown language falls back to English.
    ui.set_language("xx").unwrap();
    assert_eq!(ui.title(), "Calculator");
}

#[test]
fn paints_the_whole_window() {
    let mut ui = ui("en", Layout::Us);
    let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let [r, g, b] = Palette::NIGHT.background;
    assert_eq!(pixels[0], [r, g, b, 255]);
    assert!(!ui.dirty());
    assert!(
        pixels.iter().any(|p| p[..3] != [r, g, b]),
        "something drawn"
    );
}

#[test]
fn the_calculator_opens_portrait_and_keeps_esc() {
    use toren_gui::app::{App, WindowSpec};
    let spec = crate::calc::Calculator::default().window();
    assert_eq!(spec, WindowSpec::new(320, 440).min(240, 320).uses_escape());
}

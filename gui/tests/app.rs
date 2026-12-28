// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app toolkit (ADR-0033) without a window system: keys, pointer,
//! focus, translations, language switching, semantics and pixels.

use toren_gui::Size;
use toren_gui::app::{
    Align, App, Button, Element, Environment, Layout, MsgId, Palette, Pointer, SemanticRole, Task,
    Text, TextSize, Ui, button, column, grid, label,
};

const EN: &str = "\
title = Counter
add = Add
reset = Reset
count = { $n ->
    [one] One click
   *[other] { $n } clicks
}
";
const SV: &str = "\
title = Räknare
add = Lägg till
reset = Nollställ
count = { $n ->
    [one] Ett klick
   *[other] { $n } klick
}
";

const TITLE: MsgId = MsgId("title");
const ADD: MsgId = MsgId("add");
const RESET: MsgId = MsgId("reset");
const COUNT: MsgId = MsgId("count");

#[derive(Default)]
struct Counter {
    clicks: i64,
}

#[derive(Clone, Debug)]
enum Msg {
    Add,
    Reset,
    Quit,
}

impl App for Counter {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(TITLE)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Add => self.clicks += 1,
            Msg::Reset => self.clicks = 0,
            Msg::Quit => return Task::Close,
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            label(Text::id(COUNT).with("n", self.clicks))
                .status()
                .size(TextSize::Title)
                .align(Align::End)
                .padding(8),
            label(Text::decimal("0.5")),
            grid(
                2,
                vec![
                    button(Text::id(ADD)).on_press(Msg::Add),
                    // Disabled while there is nothing to reset.
                    if self.clicks > 0 {
                        button(Text::id(RESET)).on_press(Msg::Reset)
                    } else {
                        button(Text::id(RESET))
                    },
                ],
            )
            .spacing(4),
        ])
        .padding(4)
    }

    fn key(&self, event: &toren_gui::app::KeyEvent) -> Option<Msg> {
        match event.text {
            Some('+') => Some(Msg::Add),
            Some('q') => Some(Msg::Quit),
            _ => None,
        }
    }
}

const SIZE: Size = Size {
    width: 240,
    height: 160,
};

fn ui(language: &str) -> Ui<Counter> {
    Ui::new(
        Counter::default(),
        Environment {
            language,
            translations: &[("en", EN), ("sv", SV)],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap()
}

fn names(ui: &Ui<Counter>) -> Vec<(SemanticRole, String, bool, bool)> {
    ui.semantics()
        .into_iter()
        .map(|n| (n.role, n.name, n.focused, n.disabled))
        .collect()
}

const TAB: u16 = 0x0f;
const ENTER: u16 = 0x1c;
const SHIFT: u16 = 0x2a;

fn tap(ui: &mut Ui<Counter>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

#[test]
fn semantic_tree_names_roles_and_disabled_buttons() {
    let ui = ui("en");
    assert_eq!(ui.title(), "Counter");
    assert_eq!(
        names(&ui),
        vec![
            (SemanticRole::Window, "Counter".into(), false, false),
            (SemanticRole::Status, "0 clicks".into(), false, false),
            (SemanticRole::Label, "0.5".into(), false, false),
            (SemanticRole::Button, "Add".into(), false, false),
            (SemanticRole::Button, "Reset".into(), false, true),
        ]
    );
}

#[test]
fn tab_skips_disabled_buttons_and_enter_presses() {
    let mut ui = ui("en");
    tap(&mut ui, TAB);
    assert!(names(&ui)[3].2, "Add focused");
    tap(&mut ui, ENTER);
    assert_eq!(ui.app().clicks, 1);
    assert_eq!(names(&ui)[1].1, "One click");
    // Reset is enabled now; focus stays on Add across the rebuild.
    assert!(names(&ui)[3].2);
    tap(&mut ui, TAB);
    assert!(names(&ui)[4].2, "Reset focused");
    ui.key(SHIFT, true);
    tap(&mut ui, TAB);
    ui.key(SHIFT, false);
    assert!(names(&ui)[3].2, "Shift+Tab back to Add");
    tap(&mut ui, TAB);
    tap(&mut ui, ENTER);
    assert_eq!(ui.app().clicks, 0);
    // Reset became disabled, so it lost focus.
    assert!(names(&ui).iter().all(|n| !n.2));
}

#[test]
fn a_click_is_press_and_release_on_the_same_button() {
    let mut ui = ui("en");
    let add = ui.semantics()[3].bounds;
    let (x, y) = (
        (add.x + add.width / 2) as i32,
        (add.y + add.height / 2) as i32,
    );
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().clicks, 1);
    // Released outside: no click.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(-5, 500, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().clicks, 1);
    // Leave cancels a press.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(0, 0, Pointer::Leave);
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().clicks, 1);
}

#[test]
fn app_keys_and_close() {
    let mut ui = ui("en");
    ui.key(SHIFT, true);
    tap(&mut ui, 0x0d); // Shift+= is '+' on the US layout
    ui.key(SHIFT, false);
    assert_eq!(ui.app().clicks, 1);
    assert!(!ui.closed());
    tap(&mut ui, 0x10); // q
    assert!(ui.closed());
}

#[test]
fn language_switch_changes_every_text_and_number() {
    let mut ui = ui("sv-SE");
    assert_eq!(ui.language(), "sv");
    assert_eq!(ui.title(), "Räknare");
    assert_eq!(names(&ui)[2].1, "0,5");
    assert_eq!(names(&ui)[3].1, "Lägg till");
    ui.set_language("de").unwrap();
    // No German file: English.
    assert_eq!(ui.language(), "en");
    assert_eq!(ui.title(), "Counter");
    assert_eq!(names(&ui)[2].1, "0.5");
}

#[test]
fn paint_draws_buttons_focus_and_text() {
    let mut ui = ui("en");
    let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
    assert!(ui.dirty());
    ui.paint(&mut pixels);
    assert!(!ui.dirty());
    let at = |pixels: &[[u8; 4]], x: u32, y: u32| pixels[y as usize * SIZE.width + x as usize];
    let night = Palette::NIGHT;
    let rgba = |c: [u8; 3]| [c[0], c[1], c[2], 255];
    assert_eq!(at(&pixels, 0, 0), rgba(night.background));
    let add = ui.semantics()[3].bounds;
    // Inside the button face, away from the label.
    assert_eq!(
        at(&pixels, add.x + 9, add.y + 3),
        rgba(night.surface_raised)
    );
    // Its corners are round: the outermost pixel shows what is behind.
    assert_eq!(at(&pixels, add.x + 1, add.y + 1), rgba(night.background));
    // Text left non-background pixels somewhere in the status line.
    let status = ui.semantics()[1].bounds;
    let inked = (status.y..status.y + status.height)
        .flat_map(|y| (status.x..status.x + status.width).map(move |x| (x, y)))
        .filter(|&(x, y)| at(&pixels, x, y) != rgba(night.background))
        .count();
    assert!(inked > 20, "status text drawn ({inked} pixels)");
    tap(&mut ui, TAB);
    ui.paint(&mut pixels);
    assert_eq!(at(&pixels, add.x + 1, add.y + 9), rgba(night.accent));
    // A buffer smaller than the window is clipped, not overrun.
    let mut small = vec![[0u8; 4]; 10];
    ui.paint(&mut small);
}

/// `TOREN_GUI_SNAPSHOT=path.ppm cargo test --test app snapshot` writes the
/// painted window for a person to look at.
#[test]
fn snapshot() {
    let Some(path) = std::env::var_os("TOREN_GUI_SNAPSHOT") else {
        return;
    };
    let mut ui = ui("sv");
    tap(&mut ui, TAB);
    tap(&mut ui, ENTER);
    tap(&mut ui, ENTER);
    let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let mut ppm = format!("P6 {} {} 255\n", SIZE.width, SIZE.height).into_bytes();
    for p in &pixels {
        ppm.extend_from_slice(&p[..3]);
    }
    std::fs::write(path, ppm).unwrap();
}

/// At 150 % the buffer is 1.5 times larger, but the layout, the semantics
/// and the hit tests stay in logical pixels (ADR-0033 section 8).
#[test]
fn scale_keeps_the_logical_layout_and_paints_larger() {
    let plain = ui("en");
    let mut scaled = ui("en");
    scaled.resize(Size {
        width: SIZE.width * 3 / 2,
        height: SIZE.height * 3 / 2,
    });
    scaled.set_scale(150);
    assert_eq!(scaled.scale(), 150);
    let bounds = |ui: &Ui<Counter>| {
        ui.semantics()
            .into_iter()
            .map(|n| n.bounds)
            .collect::<Vec<_>>()
    };
    assert_eq!(bounds(&scaled), bounds(&plain));
    // A click in buffer pixels lands on the logical button.
    let add = scaled.semantics()[3].bounds;
    let (x, y) = (
        ((add.x + add.width / 2) * 3 / 2) as i32,
        ((add.y + add.height / 2) * 3 / 2) as i32,
    );
    scaled.pointer(x, y, Pointer::Press(Button::Primary));
    scaled.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(scaled.app().clicks, 1);
    // The button face is painted at its physical place.
    let width = SIZE.width * 3 / 2;
    let mut pixels = vec![[0u8; 4]; width * SIZE.height * 3 / 2];
    scaled.paint(&mut pixels);
    let night = Palette::NIGHT.surface_raised;
    let face = pixels[((add.y + 3) * 3 / 2) as usize * width + ((add.x + 9) * 3 / 2) as usize];
    assert_eq!(face, [night[0], night[1], night[2], 255]);
    // Out-of-range scales are ignored.
    scaled.set_scale(99);
    assert_eq!(scaled.scale(), 150);
}

/// GUI-092: semantic bounds are logical; `to_buffer` turns any point of
/// them into buffer pixels that hit the same widget at every scale,
/// including its first and last logical pixel.
#[test]
fn logical_bounds_convert_to_buffer_pixels_at_fractional_scales() {
    for scale in [100u32, 125, 150, 175, 200] {
        let mut ui = ui("en");
        ui.resize(Size {
            width: SIZE.width * scale as usize / 100,
            height: SIZE.height * scale as usize / 100,
        });
        ui.set_scale(scale);
        let add = ui.semantics()[3].bounds;
        let last = (
            (add.x + add.width - 1) as i32,
            (add.y + add.height - 1) as i32,
        );
        for (n, (x, y)) in [add.center(), (add.x as i32, add.y as i32), last]
            .into_iter()
            .enumerate()
        {
            let (bx, by) = ui.to_buffer(x, y);
            ui.pointer(bx, by, Pointer::Press(Button::Primary));
            ui.pointer(bx, by, Pointer::Release(Button::Primary));
            assert_eq!(ui.app().clicks, n as i64 + 1, "scale {scale} point {n}");
        }
    }
}

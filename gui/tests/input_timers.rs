// SPDX-License-Identifier: MIT OR Apache-2.0
//! Secondary clicks and timers (ADR-0033 section 1, GUI-085 and GUI-087),
//! driven headless: a one-cell game that is revealed with the primary
//! button, flagged with the secondary one, and runs a clock while played.

use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{
    App, Button, Element, Environment, Layout, Palette, Pointer, Task, Text, Timer, Ui, after,
    button, column, every, label, stopwatch,
};

#[derive(Default)]
struct Cell {
    flagged: bool,
    revealed: bool,
    playing: bool,
    clock: Duration,
    blinks: u32,
    hint: bool,
    hint_shown: u32,
}

#[derive(Clone, Debug)]
enum Msg {
    Reveal,
    Flag,
    Elapsed(Duration),
    Blink,
    Hint,
}

impl App for Cell {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::data("Cell") // i18n: data (test fixture)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Reveal => {
                self.revealed = true;
                self.playing = false;
            }
            Msg::Flag => {
                self.flagged = !self.flagged;
                self.playing = true;
            }
            Msg::Elapsed(time) => self.clock = time,
            Msg::Blink => self.blinks += 1,
            Msg::Hint => self.hint_shown += 1,
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        let cell = button(Text::data(if self.flagged { "F" } else { "?" }));
        let cell = if self.revealed {
            cell
        } else {
            cell.on_press(Msg::Reveal).on_secondary_press(Msg::Flag)
        };
        column(vec![label(Text::data("")), cell.fill()]) // i18n: data (test fixture)
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let mut timers = Vec::new();
        if self.playing {
            timers.push(stopwatch("clock", Duration::from_secs(1), Msg::Elapsed));
            timers.push(every("blink", Duration::from_millis(500), Msg::Blink));
        }
        if self.hint {
            timers.push(after("hint", Duration::from_secs(3), Msg::Hint));
        }
        timers
    }
}

fn ui(cell: Cell) -> Ui<Cell> {
    Ui::new(
        cell,
        Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        Size {
            width: 100,
            height: 100,
        },
    )
    .unwrap()
}

fn centre(ui: &Ui<Cell>) -> (i32, i32) {
    let b = ui.semantics()[2].bounds;
    ((b.x + b.width / 2) as i32, (b.y + b.height / 2) as i32)
}

fn click(ui: &mut Ui<Cell>, button: Button) {
    let (x, y) = centre(ui);
    ui.pointer(x, y, Pointer::Press(button));
    ui.pointer(x, y, Pointer::Release(button));
}

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[test]
fn secondary_click_sends_its_own_message() {
    let mut ui = ui(Cell::default());
    click(&mut ui, Button::Secondary);
    assert!(ui.app().flagged && !ui.app().revealed);
    click(&mut ui, Button::Middle);
    assert!(
        ui.app().flagged && !ui.app().revealed,
        "middle does nothing"
    );
    click(&mut ui, Button::Primary);
    assert!(ui.app().revealed);
    // Revealed: no handlers, so the cell is disabled and ignores both.
    assert!(ui.semantics()[2].disabled);
    click(&mut ui, Button::Secondary);
    assert!(ui.app().flagged);
}

#[test]
fn a_click_needs_the_same_button_down_and_up() {
    let mut ui = ui(Cell::default());
    let (x, y) = centre(&ui);
    ui.pointer(x, y, Pointer::Press(Button::Secondary));
    // A primary press during the secondary click is ignored, and so is
    // its release.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert!(!ui.app().revealed && !ui.app().flagged);
    ui.pointer(x, y, Pointer::Release(Button::Secondary));
    assert!(ui.app().flagged && !ui.app().revealed);
    // Released outside: no click.
    ui.pointer(x, y, Pointer::Press(Button::Secondary));
    ui.pointer(-1, -1, Pointer::Release(Button::Secondary));
    assert!(ui.app().flagged);
}

#[test]
fn menu_key_and_shift_f10_are_the_keyboard_secondary_click() {
    const TAB: u16 = 0x0f;
    const SHIFT: u16 = 0x2a;
    const F10: u16 = 0x44;
    const MENU: u16 = 0x15d;
    let mut ui = ui(Cell::default());
    let tap = |ui: &mut Ui<Cell>, code| {
        ui.key(code, true);
        ui.key(code, false);
    };
    // Nothing focused yet: nothing happens.
    tap(&mut ui, MENU);
    assert!(!ui.app().flagged);
    tap(&mut ui, TAB);
    tap(&mut ui, MENU);
    assert!(ui.app().flagged);
    // F10 alone is not a secondary click.
    tap(&mut ui, F10);
    assert!(ui.app().flagged);
    ui.key(SHIFT, true);
    tap(&mut ui, F10);
    ui.key(SHIFT, false);
    assert!(!ui.app().flagged);
}

#[test]
fn timers_start_with_their_state_and_stop_without_it() {
    let mut ui = ui(Cell::default());
    ui.tick(secs(100));
    assert_eq!(ui.next_timer(), None);
    click(&mut ui, Button::Secondary); // starts play at 100 s
    assert_eq!(ui.next_timer(), Some(Duration::from_millis(100_500)));
    ui.tick(Duration::from_millis(100_400));
    assert_eq!(ui.app().blinks, 0);
    ui.tick(secs(101));
    assert_eq!(ui.app().blinks, 1, "blink at 100.5, not twice at 101");
    assert_eq!(ui.app().clock, secs(1));
    // Late by 3.7 s: each timer fires once, with the true elapsed time.
    ui.tick(Duration::from_millis(104_700));
    assert_eq!(ui.app().clock, Duration::from_millis(4_700));
    assert_eq!(ui.app().blinks, 2);
    // The schedule does not drift: next clock tick at 105 s.
    ui.tick(secs(105));
    assert_eq!(ui.app().clock, secs(5));
    // Revealing ends play: both timers stop.
    click(&mut ui, Button::Primary);
    assert_eq!(ui.next_timer(), None);
    ui.tick(secs(200));
    assert_eq!(ui.app().clock, secs(5));
}

#[test]
fn after_fires_once_and_can_be_cancelled() {
    let mut ui = ui(Cell {
        hint: true,
        ..Cell::default()
    });
    // A timer listed before the first clock reading starts at that reading.
    assert_eq!(ui.next_timer(), Some(Duration::ZERO));
    ui.tick(secs(50));
    assert_eq!(ui.next_timer(), Some(secs(53)));
    ui.tick(secs(53));
    ui.tick(secs(60));
    assert_eq!(ui.app().hint_shown, 1, "fires once while listed");
    assert_eq!(ui.next_timer(), None);
}

#[test]
fn the_clock_never_goes_back() {
    let mut ui = ui(Cell::default());
    ui.tick(secs(10));
    click(&mut ui, Button::Secondary);
    ui.tick(secs(5));
    assert_eq!(ui.app().clock, Duration::ZERO);
    ui.tick(secs(11));
    assert_eq!(ui.app().clock, secs(1));
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! `list` (ADR-0041 section 2): rows on demand, wheel, keys, scroll bar,
//! double click, and what a screen reader hears.

use std::cell::Cell;
use std::time::Duration;
use toren_gui::Size;
use toren_gui::app::{
    Align, App, Button, DOUBLE_CLICK, Element, Environment, Layout, Length, Palette, Pointer, Role,
    SCROLL_BAR, SemanticNode, SemanticRole, Task, Text, Ui, canvas, column, label, list, row,
    scancode,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Select(usize),
    Activate(usize),
    Secondary(usize),
}

struct Files {
    count: usize,
    selected: Option<usize>,
    heard: Vec<Msg>,
    built: Cell<usize>,
    /// The next message does this.
    task: Task,
}

impl App for Files {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::data("Files") // i18n: data (test)
    }

    fn update(&mut self, message: Msg) -> Task {
        if let Msg::Select(row) = message {
            self.selected = Some(row);
        }
        self.heard.push(message);
        std::mem::replace(&mut self.task, Task::None)
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            label(Text::data("Heading")).length(Length::Fixed(20)), // i18n: data (test)
            Element::from(
                list(self.count, |index| {
                    self.built.set(self.built.get() + 1);
                    row(vec![
                        Element::from(canvas(16.0, 16.0).circle(8.0, 8.0, 6.0, Role::Accent))
                            .length(Length::Fixed(24)),
                        label(Text::data(format!("file {index}"))).align(Align::Start),
                        label(Text::data(format!("{index} kB"))).length(Length::Fixed(60)),
                    ])
                })
                .row_height(20)
                .name(Text::data("Folder")) // i18n: data (test)
                .selected(self.selected)
                .on_select(Msg::Select)
                .on_activate(Msg::Activate)
                .on_secondary(Msg::Secondary),
            )
            .id("files"),
        ])
    }
}

/// Ten rows of 20 pixels fit below the heading.
const SIZE: Size = Size {
    width: 300,
    height: 225,
};

fn ui(count: usize) -> Ui<Files> {
    let files = Files {
        count,
        selected: None,
        heard: Vec::new(),
        built: Cell::new(0),
        task: Task::None,
    };
    let environment = Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let mut ui = Ui::new(files, environment, SIZE).unwrap();
    ui.tick(Duration::ZERO);
    ui
}

fn rows<A: App>(ui: &Ui<A>) -> Vec<SemanticNode> {
    let mut nodes = ui.semantics();
    nodes.retain(|n| n.role == SemanticRole::ListItem);
    nodes
}

fn first(ui: &Ui<Files>) -> usize {
    rows(ui)[0].position.unwrap().0
}

fn tap<A: App>(ui: &mut Ui<A>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

/// Press and release on the row in view at `place`.
fn press(ui: &mut Ui<Files>, place: usize, button: Button) {
    let (x, y) = rows(ui)[place].bounds.center();
    ui.pointer(x, y, Pointer::Press(button));
    ui.pointer(x, y, Pointer::Release(button));
}

#[test]
fn only_the_rows_in_view_are_built_and_each_is_one_item() {
    let mut ui = ui(100_000);
    assert_eq!(ui.app().built.get(), 10);
    let nodes = ui.semantics();
    let folder = &nodes[2];
    assert_eq!(
        (folder.role, folder.name.as_str(), folder.position),
        (SemanticRole::List, "Folder", Some((0, 100_000)))
    );
    // The texts of a row are its name, not nodes of their own.
    assert_eq!(nodes.len(), 3 + 10);
    let row = &rows(&ui)[3];
    assert_eq!(row.name, "file 3, 3 kB");
    assert_eq!(row.position, Some((3, 100_000)));
    assert_eq!((row.bounds.y, row.bounds.height), (80, 20));
    assert_eq!(row.bounds.width, 300 - SCROLL_BAR);
    // The end of a very long list is as near as its start.
    ui.pointer(50, 100, Pointer::Wheel(-1_000_000));
    assert_eq!(rows(&ui)[9].position, Some((99_999, 100_000)));
}

#[test]
fn the_wheel_scrolls_whole_rows_and_stops_at_both_ends() {
    let mut ui = ui(30);
    ui.pointer(50, 100, Pointer::Wheel(-1));
    assert_eq!(first(&ui), 3);
    ui.pointer(50, 100, Pointer::Wheel(-100));
    assert_eq!(first(&ui), 20);
    ui.pointer(50, 100, Pointer::Wheel(2));
    assert_eq!(first(&ui), 14);
    ui.pointer(50, 100, Pointer::Wheel(i32::MIN));
    ui.pointer(50, 100, Pointer::Wheel(i32::MAX));
    assert_eq!(first(&ui), 0);
    // Not over the heading, and the app hears nothing.
    ui.pointer(50, 10, Pointer::Wheel(-1));
    assert_eq!(first(&ui), 0);
    assert!(ui.app().heard.is_empty());
}

#[test]
fn keys_move_the_selection_and_keep_it_in_view() {
    let mut ui = ui(30);
    tap(&mut ui, scancode::TAB);
    let down = scancode::ARROW_DOWN;
    // From nothing to the first row, then on.
    for expected in 0..12 {
        tap(&mut ui, down);
        assert_eq!(ui.app().selected, Some(expected));
    }
    assert_eq!(first(&ui), 2);
    let marked = rows(&ui).into_iter().find(|n| n.selected).unwrap();
    assert!(marked.focused);
    assert_eq!(marked.position, Some((11, 30)));
    tap(&mut ui, scancode::PAGE_DOWN);
    assert_eq!((ui.app().selected, first(&ui)), (Some(21), 12));
    tap(&mut ui, scancode::END);
    assert_eq!((ui.app().selected, first(&ui)), (Some(29), 20));
    // Nothing to tell at the end.
    let heard = ui.app().heard.len();
    tap(&mut ui, down);
    assert_eq!(ui.app().heard.len(), heard);
    tap(&mut ui, scancode::HOME);
    assert_eq!((ui.app().selected, first(&ui)), (Some(0), 0));
    tap(&mut ui, scancode::ENTER);
    tap(&mut ui, scancode::CONTEXT_MENU);
    let heard = &ui.app().heard;
    assert_eq!(
        heard[heard.len() - 2..],
        [Msg::Activate(0), Msg::Secondary(0)]
    );
}

#[test]
fn a_double_click_opens_and_two_slow_or_different_presses_do_not() {
    let mut ui = ui(30);
    press(&mut ui, 2, Button::Primary);
    ui.tick(DOUBLE_CLICK);
    press(&mut ui, 2, Button::Primary);
    assert_eq!(ui.app().heard.last(), Some(&Msg::Activate(2)));
    // A third press starts over.
    press(&mut ui, 2, Button::Primary);
    assert_eq!(ui.app().heard.last(), Some(&Msg::Select(2)));
    press(&mut ui, 3, Button::Primary);
    ui.tick(DOUBLE_CLICK * 2 + Duration::from_millis(1));
    press(&mut ui, 3, Button::Primary);
    assert_eq!(ui.app().heard.last(), Some(&Msg::Select(3)));
    press(&mut ui, 5, Button::Secondary);
    let heard = &ui.app().heard;
    assert_eq!(
        heard[heard.len() - 2..],
        [Msg::Select(5), Msg::Secondary(5)]
    );
    // Below the last row there is nothing to choose.
    let heard = heard.len();
    ui.pointer(50, 222, Pointer::Press(Button::Primary));
    assert_eq!(ui.app().heard.len(), heard);
}

#[test]
fn a_shorter_list_moves_back_and_scroll_to_goes_to_a_row() {
    let mut ui = ui(30);
    ui.pointer(50, 100, Pointer::Wheel(-100));
    assert_eq!(first(&ui), 20);
    press(&mut ui, 0, Button::Primary);
    let mut app = ui.into_app();
    app.task = Task::ScrollTo("files", 7);
    let files = Files { count: 40, ..app };
    let mut ui = self::ui(0);
    assert!(rows(&ui).is_empty());
    tap(&mut ui, scancode::TAB);
    tap(&mut ui, scancode::ARROW_DOWN);
    assert!(ui.app().heard.is_empty());
    let environment = Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let mut ui = Ui::new(files, environment, SIZE).unwrap();
    // Row 20 was selected, so the list opens there; ScrollTo wins later.
    assert_eq!(first(&ui), 11);
    press(&mut ui, 0, Button::Primary);
    assert_eq!(first(&ui), 7);
    // A taller window shows more, without a gap at the end.
    ui.pointer(50, 100, Pointer::Wheel(-100));
    ui.resize(Size {
        height: 425,
        ..SIZE
    });
    assert_eq!((first(&ui), rows(&ui).len()), (20, 20));
}

#[test]
fn the_scroll_bar_is_dragged_until_the_release() {
    let mut ui = ui(200);
    let x = 300 - SCROLL_BAR as i32 / 2;
    ui.pointer(x, 25, Pointer::Press(Button::Primary));
    assert_eq!(first(&ui), 0);
    // The pointer may leave the bar sideways.
    ui.pointer(10, 125, Pointer::Motion);
    let middle = first(&ui);
    assert!((90..=130).contains(&middle), "{middle}");
    ui.pointer(10, 9999, Pointer::Motion);
    assert_eq!(first(&ui), 190);
    ui.pointer(10, 9999, Pointer::Release(Button::Primary));
    ui.pointer(10, 30, Pointer::Motion);
    assert_eq!(first(&ui), 190);
    // A press beside the handle brings it there.
    ui.pointer(x, 22, Pointer::Press(Button::Primary));
    ui.pointer(x, 22, Pointer::Release(Button::Primary));
    assert_eq!(first(&ui), 0);
    assert!(ui.app().heard.is_empty());
}

/// Repaints are whole frames in disguise, at every scale, and small ones
/// where little changed.
#[test]
fn a_repaint_shows_what_a_whole_paint_does() {
    for scale in [100, 125, 200] {
        let mut ui = ui(50);
        ui.set_scale(scale);
        let mut frame = vec![[0; 4]; SIZE.width * SIZE.height];
        ui.paint(&mut frame);
        for step in 0..24 {
            match step {
                0 => tap(&mut ui, scancode::TAB),
                8 => ui.pointer(60, 100, Pointer::Wheel(-2)),
                16 => ui.pointer(60, 100, Pointer::Wheel(1)),
                _ => tap(&mut ui, scancode::ARROW_DOWN),
            }
            let changed = ui.repaint(&mut frame);
            if step == 2 && scale == 100 {
                assert_eq!(changed.unwrap().height, 40, "two rows");
            }
            let mut whole = vec![[0; 4]; frame.len()];
            ui.paint(&mut whole);
            let near = |a: &[u8; 4], b: &[u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 8);
            assert!(
                frame.iter().zip(&whole).all(|(a, b)| near(a, b)),
                "{scale} {step}"
            );
        }
    }
}

struct Long(&'static str, bool);

impl App for Long {
    type Message = ();
    fn title(&self) -> Text {
        Text::data("") // i18n: data (test)
    }
    fn update(&mut self, (): ()) -> Task {
        Task::None
    }
    fn view(&self) -> Element<'_, ()> {
        let text = label(Text::data(self.0)).align(Align::Start);
        let text = if self.1 { text.truncate() } else { text };
        row(vec![text, label(Text::data(""))]).length(Length::Fixed(60)) // i18n: data (test)
    }
}

#[test]
fn a_truncated_text_stays_on_its_line_and_in_its_column() {
    let environment = || Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = Size {
        width: 200,
        height: 60,
    };
    // Where there is ink: (right edge, height).
    let ink = |text, truncate| {
        let mut ui = Ui::new(Long(text, truncate), environment(), size).unwrap();
        let mut frame = vec![[0; 4]; size.width * size.height];
        ui.paint(&mut frame);
        let back = frame[size.width - 1];
        let marked = |(at, p): (usize, &[u8; 4])| (*p != back).then_some(at);
        let marks: Vec<usize> = frame.iter().enumerate().filter_map(marked).collect();
        let right = marks.iter().map(|at| at % size.width).max().unwrap();
        let height = marks.last().unwrap() / size.width - marks[0] / size.width;
        (right, height, ui.semantics()[1].name.clone())
    };
    for text in [
        "a file name with many words in it that goes on.txt",
        "averylongfilenamewithoutanyspacesatallinit.txt",
    ] {
        let (right, height, name) = ink(text, true);
        assert!((60..101).contains(&right), "{right}");
        assert!(height < 22, "{height}");
        assert_eq!(name, text);
        assert!(ink(text, false).1 > 22);
    }
    // A text that fits is left alone.
    assert_eq!(ink("short", true), ink("short", false));
}

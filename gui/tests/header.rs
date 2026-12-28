// SPDX-License-Identifier: MIT OR Apache-2.0
//! The title bar an app fills itself (ADR-0070).
#![cfg(feature = "app")]

use core::time::Duration;
use toren_gui::app::*;
use toren_gui::{Size, WindowState};

struct Notes {
    own: bool,
    sidebar: u32,
    added: u32,
}

#[derive(Clone)]
enum Msg {
    Add,
    DropBar,
}

impl App for Notes {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::data("Notes") // i18n: data (test)
    }
    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Add => self.added += 1,
            Msg::DropBar => self.own = false,
        }
        Task::None
    }
    fn view(&self) -> Element<'_, Msg> {
        let drop = button(Text::data("Drop")).id("drop"); // i18n: data (test)
        column(vec![drop.on_press(Msg::DropBar).fill()])
    }
    fn header(&self) -> Option<Header<'_, Msg>> {
        let add = button(Text::data("+")).on_press(Msg::Add); // i18n: data (test)
        let bar = Header::new().start(vec![add.length(Length::Fixed(34))]);
        let bar = match self.sidebar {
            0 => bar,
            wide => bar.sidebar(wide).page(Text::data("Page")), // i18n: data (test)
        };
        self.own.then_some(bar)
    }
}

const SIZE: Size = Size {
    width: 400,
    height: 240,
};

fn window(language: &str, own: bool) -> Ui<Notes> {
    with_sidebar(language, own, 0)
}

fn with_sidebar(language: &str, own: bool, sidebar: u32) -> Ui<Notes> {
    let environment = Environment {
        language,
        translations: &[("en", ""), ("sv", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let app = Notes {
        own,
        sidebar,
        added: 0,
    };
    let mut ui = Ui::new(app, environment, SIZE).unwrap();
    ui.tick(Duration::from_secs(1));
    ui.set_activity(true, false);
    ui
}

fn bounds(ui: &Ui<Notes>, name: &str) -> Rect {
    let nodes = ui.semantics();
    let node = nodes
        .iter()
        .find(|node| node.name == name && node.role != SemanticRole::Window);
    node.unwrap_or_else(|| panic!("no {name}: {nodes:?}"))
        .bounds
}

fn click(ui: &mut Ui<Notes>, name: &str) {
    let (x, y) = bounds(ui, name).center();
    ui.pointer(x, y, Pointer::Motion);
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn pixel(ui: &mut Ui<Notes>, x: usize, y: usize) -> [u8; 3] {
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let [r, g, b, _] = pixels[y * SIZE.width + x];
    [r, g, b]
}

#[test]
fn a_window_without_one_is_all_view() {
    let ui = window("en", false);
    assert!(!ui.has_header());
    assert_eq!(bounds(&ui, "Drop").y, 0);
    assert!(!ui.semantics().iter().any(|node| node.name == "Close"));
}

#[test]
fn the_bar_has_the_apps_elements_the_title_and_the_window_buttons() {
    let mut ui = window("en", true);
    assert!(ui.has_header());
    let view = bounds(&ui, "Drop");
    assert_eq!((view.y, view.height), (HEADER_HEIGHT, 200));
    // The title is in the middle of the window.
    let (x, y) = bounds(&ui, "Notes").center();
    assert!((198..=202).contains(&x) && y == 20, "{x},{y}");
    let names = ["Minimize", "Maximize", "Close"].map(|name| bounds(&ui, name));
    assert!(names.is_sorted_by_key(|place| place.x));
    assert_eq!(names[2].x + names[2].width, 400);
    click(&mut ui, "+");
    assert_eq!(ui.app().added, 1);
    assert_eq!(ui.take_window_command(), None);
}

#[test]
fn the_window_buttons_ask_for_what_they_say() {
    let mut ui = window("en", true);
    click(&mut ui, "Minimize");
    assert_eq!(ui.take_window_command(), Some(WindowCommand::Minimize));
    assert_eq!(ui.take_window_command(), None);
    click(&mut ui, "Maximize");
    assert_eq!(ui.take_window_command(), Some(WindowCommand::Maximize));
    ui.set_window_state(WindowState::Maximized);
    click(&mut ui, "Restore");
    assert_eq!(ui.take_window_command(), Some(WindowCommand::Restore));
    // None of it took the keyboard from the app.
    assert_eq!(ui.focused(), None);
    assert!(!ui.closed());
    click(&mut ui, "Close");
    assert!(ui.closed());
}

#[test]
fn tab_comes_to_the_window_buttons_last_and_enter_presses_them() {
    let mut ui = window("en", true);
    let mut order = Vec::new();
    for _ in 0..5 {
        ui.key(scancode::TAB, true);
        ui.key(scancode::TAB, false);
        let nodes = ui.semantics();
        order.extend(nodes.into_iter().find(|n| n.focused).map(|n| n.name));
    }
    assert_eq!(order, ["+", "Drop", "Minimize", "Maximize", "Close"]);
    ui.key(scancode::ENTER, true);
    assert!(ui.closed());
}

#[test]
fn the_bar_moves_the_window_and_a_double_click_maximizes_it() {
    let mut ui = window("en", true);
    let press = |ui: &mut Ui<Notes>, y, ms| {
        ui.tick(Duration::from_millis(ms));
        ui.pointer(100, y, Pointer::Press(Button::Primary));
        ui.pointer(100, y, Pointer::Release(Button::Primary));
        ui.take_window_command()
    };
    assert_eq!(press(&mut ui, 20, 2000), Some(WindowCommand::Move));
    assert_eq!(press(&mut ui, 20, 2300), Some(WindowCommand::Maximize));
    // The third press starts anew, and a slow second one is no double click.
    assert_eq!(press(&mut ui, 20, 2400), Some(WindowCommand::Move));
    assert_eq!(press(&mut ui, 20, 3000), Some(WindowCommand::Move));
    // Below the bar is the app's.
    assert_eq!(press(&mut ui, HEADER_HEIGHT as i32, 3100), None);
}

#[test]
fn it_shows_the_focus_and_the_button_under_the_pointer() {
    let night = Palette::NIGHT;
    let mut ui = window("en", true);
    assert_eq!(pixel(&mut ui, 60, 20), night.surface);
    let close = bounds(&ui, "Close");
    let disc = (close.x as usize + 17, 10);
    assert_eq!(pixel(&mut ui, disc.0, disc.1), night.surface_raised);
    ui.pointer(disc.0 as i32, disc.1 as i32, Pointer::Motion);
    assert_eq!(pixel(&mut ui, disc.0, disc.1), night.error);
    ui.pointer(0, 0, Pointer::Leave);
    ui.set_activity(false, false);
    assert_eq!(pixel(&mut ui, 60, 20), night.background);
    assert_eq!(pixel(&mut ui, disc.0, disc.1), night.background);
}

#[test]
fn a_window_never_loses_its_bar_and_says_it_in_the_users_language() {
    let mut ui = window("sv", true);
    click(&mut ui, "Drop");
    assert!(!ui.app().own && ui.has_header());
    ui.set_language("de").unwrap();
    click(&mut ui, "Schließen");
    assert!(ui.closed());
}

#[test]
fn a_sidebar_goes_up_to_the_top_with_the_title_above_it() {
    let night = Palette::NIGHT;
    let mut ui = with_sidebar("en", true, 120);
    let title = bounds(&ui, "Notes");
    assert_eq!(title.center(), (60, 20));
    // The page's name is in the middle over the view beside it.
    assert_eq!(bounds(&ui, "Page").center(), (260, 20));
    // The app's elements and the rest of the bar are beside it.
    assert!(bounds(&ui, "+").x >= 120);
    assert_eq!(pixel(&mut ui, 4, 4), night.surface);
    assert_eq!(pixel(&mut ui, 200, 20), night.background);
    // It moves the window too.
    ui.pointer(20, 20, Pointer::Press(Button::Primary));
    assert_eq!(ui.take_window_command(), Some(WindowCommand::Move));
}

/// One line of text, in bold or not.
struct Line(bool);

impl App for Line {
    type Message = ();
    fn title(&self) -> Text {
        Text::data("Line") // i18n: data (test)
    }
    fn update(&mut self, (): ()) -> Task {
        self.0 = true;
        Task::None
    }
    fn view(&self) -> Element<'_, ()> {
        let line = label(Text::data("Theme files")); // i18n: data (test)
        if self.0 { line.bold() } else { line }
    }
    fn page_opened(&self, _page: &str) -> Option<()> {
        Some(())
    }
}

/// How much ink the line has.
fn ink(ui: &mut Ui<Line>) -> u64 {
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let above = |p: &[u8; 4]| u64::from(p[1].saturating_sub(Palette::NIGHT.background[1]));
    pixels.iter().map(above).sum()
}

#[test]
fn a_bold_text_has_more_ink_and_without_a_bold_font_it_is_as_the_others() {
    let line = |fonts| {
        let environment = Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts,
        };
        Ui::new(Line(false), environment, SIZE).unwrap()
    };
    let mut both = line(Vec::new());
    let normal = ink(&mut both);
    // The change alone paints it again.
    both.set_page("bold");
    assert!(ink(&mut both) > normal * 11 / 10);

    let regular = include_bytes!("../../assets/fonts/NotoSans-Regular.ttf");
    let mut one = line(vec![regular.as_slice().into()]);
    assert_eq!(ink(&mut one), normal);
    one.set_page("bold");
    assert_eq!(ink(&mut one), normal);
}

/// A window with a field on a panel, whose button is only text.
struct Field(bool);

impl App for Field {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::data("Field") // i18n: data (test)
    }
    fn update(&mut self, _: Msg) -> Task {
        Task::None
    }
    fn view(&self) -> Element<'_, Msg> {
        let dot: Element<'_, Msg> = canvas(20.0, 20.0).into();
        let button = button(Text::data("Go")).flat().on_press(Msg::Add); // i18n: data (test)
        let field = row(vec![
            dot.length(Length::Fixed(20)),
            button.length(Length::Fixed(60)),
        ]);
        let field = if self.0 { field.panel() } else { field };
        column(vec![field.length(Length::Fixed(40))]).padding(10)
    }
}

#[test]
fn a_panel_is_a_round_face_that_only_shows() {
    let draw = |panel| {
        let environment = Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let mut ui = Ui::new(Field(panel), environment, SIZE).unwrap();
        let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
        ui.paint(&mut pixels);
        (ui.semantics().len(), pixels)
    };
    let ((plain, without), (nodes, with)) = (draw(false), draw(true));
    // Nothing more to tell about, and no other widget has moved.
    assert_eq!(plain, nodes);
    let at = |pixels: &[[u8; 4]], x: usize, y: usize| pixels[y * SIZE.width + x];
    // The middle, and below the canvas, which stands on the panel.
    for (x, y) in [(200, 30), (20, 30), (20, 12)] {
        assert_ne!(at(&with, x, y), at(&without, x, y), "{x},{y}");
        assert_eq!(at(&with, x, y), at(&with, 200, 30));
    }
    // The corner is round, and beside the panel is the window.
    for (x, y) in [(10, 10), (5, 30), (200, 60)] {
        assert_eq!(at(&with, x, y), at(&without, x, y), "{x},{y}");
    }
}

/// A panel in the title bar, with a sidebar this wide.
struct Search(u32);

impl App for Search {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::data("Search") // i18n: data (test)
    }
    fn update(&mut self, _: Msg) -> Task {
        Task::None
    }
    fn view(&self) -> Element<'_, Msg> {
        label(Text::data("")) // i18n: data (test)
    }
    fn header(&self) -> Option<Header<'_, Msg>> {
        let field = row(vec![label(Text::data(""))]).panel(); // i18n: data (test)
        let bar = Header::new().start(vec![field.length(Length::Fixed(100))]);
        Some(bar.sidebar(self.0))
    }
}

#[test]
fn a_panel_stands_out_from_the_title_bar_with_and_without_a_sidebar() {
    for sidebar in [0, 100] {
        let environment = Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let mut ui = Ui::new(Search(sidebar), environment, SIZE).unwrap();
        for focused in [true, false] {
            ui.set_activity(focused, false);
            let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
            ui.paint(&mut pixels);
            let at = |x: u32, y: usize| pixels[y * SIZE.width + x as usize];
            // In the field, and above it.
            let (field, bar) = (at(sidebar + 50, 20), at(sidebar + 50, 1));
            assert_ne!(field, bar, "{sidebar} {focused}");
        }
    }
}

/// A panel with two lines that lead on.
struct Lines(Option<u8>);

impl App for Lines {
    type Message = u8;
    fn title(&self) -> Text {
        Text::data("Lines") // i18n: data (test)
    }
    fn update(&mut self, line: u8) -> Task {
        self.0 = Some(line);
        Task::None
    }
    fn view(&self) -> Element<'_, u8> {
        // i18n: data (test)
        let line = |name, at| {
            button(Text::data(name))
                .detail(Text::data("More")) // i18n: data (test)
                .flat()
                .on_press(at)
        };
        column(vec![
            column(vec![line("One", 1), divider(), line("Two", 2)]).panel(),
        ])
    }
}

#[test]
fn a_line_with_a_detail_is_one_button() {
    let environment = Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let mut ui = Ui::new(Lines(None), environment, SIZE).unwrap();
    let nodes = ui.semantics();
    let find = |name: &str| nodes.iter().find(|n| n.name == name).unwrap().bounds;
    let (one, more, two) = (find("One"), find("More"), find("Two"));
    assert_eq!(two.y, one.y + one.height + 1, "the divider");
    let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let [r, g, b] = Palette::NIGHT.surface_raised;
    let middle = (two.y as usize - 1) * SIZE.width + SIZE.width / 2;
    assert_eq!(pixels[middle], [r, g, b, 255]);
    assert!(more.y > one.y && more.y + more.height <= two.y, "{more:?}");
    // The text, the line below it and the arrow at the end all press it.
    let end = two.x + two.width - 15;
    for (x, y, line) in [
        (more.x + 5, more.y + 5, 1),
        (end, two.y + two.height / 2, 2),
        (one.x + 20, one.y + 12, 1),
    ] {
        ui.pointer(x as i32, y as i32, Pointer::Press(Button::Primary));
        ui.pointer(x as i32, y as i32, Pointer::Release(Button::Primary));
        assert_eq!(ui.app().0, Some(line), "{x},{y}");
    }
}

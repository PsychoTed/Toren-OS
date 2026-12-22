// SPDX-License-Identifier: MIT OR Apache-2.0
//! Canvas (GUI-086): drawing in canvas units with theme roles, regions in
//! the semantic tree, keyboard navigation between regions, pointer events
//! in canvas units, and the fit to any window size and scale.

use toren_gui::Size;
use toren_gui::app::{
    App, Button, CanvasPointer, Element, Environment, Fit, Image, Layout, MsgId, Palette, Pointer,
    Role, SemanticRole, Task, Text, TextStyle, Ui, WidgetKey, canvas, column, label, path, region,
    row, scancode,
};

const EN: &str = "\
title = Board
board = Game board
cell = Row { $row }, column { $col }, { $state ->
    [flagged] flagged
   *[covered] covered
}
mark = !
";
const SV: &str = "\
title = Bräde
board = Spelplan
cell = Rad { $row }, kolumn { $col }, { $state ->
    [flagged] markerad
   *[covered] outforskad
}
mark = !
";

const BOARD: MsgId = MsgId("board");
const CELL: MsgId = MsgId("cell");
const TITLE: MsgId = MsgId("title");
const MARK: MsgId = MsgId("mark");

/// A 3 x 2 board (3 columns, 2 rows), one canvas unit per cell.
#[derive(Default)]
struct Board {
    flagged: [bool; 6],
    opened: Vec<u32>,
    cursor: Option<u32>,
    pointer: Vec<CanvasPointer>,
    /// Remove the last cell from the view (to test focus on a vanished region).
    shrink: bool,
    fit: Option<Fit>,
    image: Option<Image>,
}

#[derive(Clone, Debug)]
enum Msg {
    Open(u32),
    Flag(u32),
    Cursor(u32),
    Pointer(CanvasPointer),
    Jump,
    Shrink,
}

const COLUMNS: u32 = 3;

impl App for Board {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(TITLE)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Open(i) => self.opened.push(i),
            Msg::Flag(i) => self.flagged[i as usize] = !self.flagged[i as usize],
            Msg::Cursor(i) => self.cursor = Some(i),
            Msg::Pointer(event) => self.pointer.push(event),
            Msg::Jump => return Task::FocusRegion("board", 5),
            Msg::Shrink => self.shrink = true,
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        let mut board = canvas(3.0, 2.0)
            .name(Text::id(BOARD))
            .background(Role::Surface)
            .on_focus(Msg::Cursor)
            .on_pointer(|event| Some(Msg::Pointer(event)));
        if let Some(fit) = self.fit {
            board = board.fit(fit);
        }
        let cells = if self.shrink { 5 } else { 6 };
        for i in 0..cells {
            let (x, y) = ((i % COLUMNS) as f32, (i / COLUMNS) as f32);
            let state = if self.flagged[i as usize] {
                "flagged" // i18n: data (Fluent selector)
            } else {
                "covered" // i18n: data (Fluent selector)
            };
            board = board
                .fill_rect(x + 0.1, y + 0.1, 0.8, 0.8, Role::SurfaceRaised)
                .region(
                    region(
                        i,
                        x,
                        y,
                        1.0,
                        1.0,
                        Text::id(CELL)
                            .with("row", i64::from(i / COLUMNS + 1))
                            .with("col", i64::from(i % COLUMNS + 1))
                            .with("state", String::from(state)),
                    )
                    .selected(self.cursor == Some(i))
                    .on_press(Msg::Open(i))
                    .on_secondary_press(Msg::Flag(i)),
                );
            if self.flagged[i as usize] {
                board = board.circle(x + 0.5, y + 0.5, 0.3, Role::Error).text(
                    x,
                    y,
                    1.0,
                    1.0,
                    Text::id(MARK),
                    TextStyle::new(0.5, Role::Background),
                );
            }
        }
        if let Some(image) = &self.image {
            board = board.image(0.0, 0.0, 1.0, 1.0, image);
        }
        board = board.stroke_path(
            path().move_to(0.0, 2.0).line_to(3.0, 2.0),
            0.02,
            Role::TextDim,
        );
        column(vec![
            label(Text::data("Status")).id("status"), // i18n: data (test)
            Element::from(board).id("board"),
        ])
    }

    fn key(&self, event: &toren_gui::app::KeyEvent) -> Option<Msg> {
        match event.text {
            Some('j') => Some(Msg::Jump),
            Some('s') => Some(Msg::Shrink),
            _ => None,
        }
    }
}

/// 340 x 222: the label takes 22, leaving a 340 x 200 canvas element. The
/// 3:2 board is contained: 300 x 200, centred, so 20 pixels of margin left
/// and right; a cell is 100 x 100.
const SIZE: Size = Size {
    width: 340,
    height: 222,
};

fn ui_with(board: Board, language: &str, size: Size) -> Ui<Board> {
    Ui::new(
        board,
        Environment {
            language,
            translations: &[("en", EN), ("sv", SV)],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        size,
    )
    .unwrap()
}

fn ui() -> Ui<Board> {
    ui_with(Board::default(), "en", SIZE)
}

fn tap(ui: &mut Ui<Board>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

fn click(ui: &mut Ui<Board>, x: i32, y: i32, button: Button) {
    ui.pointer(x, y, Pointer::Press(button));
    ui.pointer(x, y, Pointer::Release(button));
}

/// The buffer pixel in the middle of a cell at 100 %.
fn cell_center(i: u32) -> (i32, i32) {
    (
        20 + 50 + 100 * (i % COLUMNS) as i32,
        22 + 50 + 100 * (i / COLUMNS) as i32,
    )
}

#[test]
fn regions_are_semantic_nodes_with_translated_names_and_bounds() {
    let mut ui = ui();
    let nodes = ui.semantics();
    // Window, label, canvas, six cells.
    assert_eq!(nodes.len(), 9);
    assert_eq!(nodes[2].role, SemanticRole::Canvas);
    assert_eq!(nodes[2].name, "Game board");
    assert_eq!(nodes[3].role, SemanticRole::Cell);
    assert_eq!(nodes[3].name, "Row 1, column 1, covered");
    assert_eq!(nodes[8].name, "Row 2, column 3, covered");
    // Contained and centred: cell 0 at (20, 22), cell 5 at (220, 122).
    assert_eq!((nodes[3].bounds.x, nodes[3].bounds.y), (20, 22));
    assert_eq!((nodes[3].bounds.width, nodes[3].bounds.height), (100, 100));
    assert_eq!((nodes[8].bounds.x, nodes[8].bounds.y), (220, 122));

    // The state is part of the name, and it is translated.
    let (x, y) = cell_center(4);
    click(&mut ui, x, y, Button::Secondary);
    assert_eq!(ui.semantics()[7].name, "Row 2, column 2, flagged");
    ui.set_language("sv").unwrap();
    assert_eq!(ui.semantics()[7].name, "Rad 2, kolumn 2, markerad");
    assert_eq!(ui.semantics()[3].name, "Rad 1, kolumn 1, outforskad");
}

#[test]
fn tab_enters_the_canvas_at_its_first_region_and_arrows_move() {
    let mut ui = ui();
    tap(&mut ui, scancode::TAB);
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("board")));
    assert_eq!(ui.focused_region(), Some(0));
    assert_eq!(ui.app().cursor, Some(0), "on_focus reports the region");
    assert!(ui.semantics()[3].focused);
    assert!(
        !ui.semantics()[2].focused,
        "the region, not the canvas, has focus"
    );
    assert!(
        ui.semantics()[3].selected,
        "the app marked its cursor selected"
    );

    tap(&mut ui, scancode::ARROW_RIGHT);
    tap(&mut ui, scancode::ARROW_RIGHT);
    assert_eq!(ui.focused_region(), Some(2));
    // The edge: nothing further right, focus stays.
    tap(&mut ui, scancode::ARROW_RIGHT);
    assert_eq!(ui.focused_region(), Some(2));
    tap(&mut ui, scancode::ARROW_DOWN);
    assert_eq!(ui.focused_region(), Some(5));
    tap(&mut ui, scancode::ARROW_LEFT);
    assert_eq!(ui.focused_region(), Some(4));
    tap(&mut ui, scancode::ARROW_UP);
    assert_eq!(ui.focused_region(), Some(1));
    assert_eq!(ui.app().cursor, Some(1));

    // Enter and Space open, the Menu key flags.
    tap(&mut ui, scancode::ENTER);
    tap(&mut ui, scancode::SPACE);
    assert_eq!(ui.app().opened, [1, 1]);
    tap(&mut ui, scancode::CONTEXT_MENU);
    assert!(ui.app().flagged[1]);
    assert_eq!(ui.semantics()[4].name, "Row 1, column 2, flagged");

    // Keys the canvas does not use still reach the app.
    ui.key(0x24, true); // J
    ui.key(0x24, false);
    assert_eq!(ui.focused_region(), Some(5), "Task::FocusRegion");
}

#[test]
fn clicks_on_regions_send_their_messages_and_focus_them() {
    let mut ui = ui();
    let (x, y) = cell_center(3);
    click(&mut ui, x, y, Button::Primary);
    assert_eq!(ui.app().opened, [3]);
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("board")));
    assert_eq!(ui.focused_region(), Some(3));
    assert_eq!(ui.app().cursor, Some(3));
    let (x, y) = cell_center(2);
    click(&mut ui, x, y, Button::Secondary);
    assert!(ui.app().flagged[2]);
    // Press on one cell, release on another: no click.
    let (x0, y0) = cell_center(0);
    let (x1, y1) = cell_center(1);
    ui.pointer(x0, y0, Pointer::Press(Button::Primary));
    ui.pointer(x1, y1, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().opened, [3]);
    // The margin of a contained board has no region.
    click(&mut ui, 5, 100, Button::Primary);
    assert_eq!(ui.app().opened, [3]);
}

#[test]
fn pointer_events_arrive_in_canvas_units_and_a_press_captures() {
    let mut ui = ui();
    let (x, y) = cell_center(4);
    ui.pointer(x, y, Pointer::Motion);
    let event = ui.app().pointer[0];
    assert_eq!(event.event, Pointer::Motion);
    assert!((event.x - 1.505).abs() < 0.01 && (event.y - 1.505).abs() < 0.01);
    assert_eq!(event.region, Some(4));

    // Drag out of the window: the canvas keeps the pointer.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(400, -30, Pointer::Motion);
    ui.pointer(400, -30, Pointer::Release(Button::Primary));
    let last = *ui.app().pointer.last().unwrap();
    assert_eq!(last.event, Pointer::Release(Button::Primary));
    assert!(last.x > 3.0 && last.y < 0.0, "outside the canvas: {last:?}");
    assert_eq!(last.region, None);
    assert!(ui.app().opened.is_empty(), "released elsewhere: no click");

    // Moving off the canvas sends Leave.
    let count = ui.app().pointer.len();
    ui.pointer(x, y, Pointer::Motion);
    ui.pointer(100, 5, Pointer::Motion); // over the label
    assert_eq!(ui.app().pointer.len(), count + 2);
    assert_eq!(ui.app().pointer.last().unwrap().event, Pointer::Leave);
}

#[test]
fn a_vanished_region_passes_focus_to_the_nearest() {
    let mut ui = ui();
    let (x, y) = cell_center(5);
    click(&mut ui, x, y, Button::Primary);
    assert_eq!(ui.focused_region(), Some(5));
    tap(&mut ui, 0x1f); // S: the app drops cell 5
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("board")));
    // Cells 2 and 4 are both one unit away: the later added (topmost) wins,
    // and on_focus tells the app.
    assert_eq!(ui.focused_region(), Some(4));
    assert_eq!(ui.app().cursor, Some(4));
    assert!(ui.semantics()[7].focused);
}

#[test]
fn a_drag_is_not_a_click_and_reports_its_source() {
    let mut ui = ui();
    let (x, y) = cell_center(4);
    // Within DRAG_DISTANCE (4 px): still a click.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x + 4, y - 4, Pointer::Motion);
    ui.pointer(x + 4, y - 4, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().opened, [4]);
    let last = *ui.app().pointer.last().unwrap();
    assert_eq!((last.origin, last.dragged), (Some(4), false));

    // Out and back onto the same region: a drag, so no click.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    let press = *ui.app().pointer.last().unwrap();
    assert_eq!((press.origin, press.dragged), (Some(4), false));
    ui.pointer(x + 5, y, Pointer::Motion);
    let moved = *ui.app().pointer.last().unwrap();
    assert_eq!((moved.origin, moved.dragged), (Some(4), true));
    ui.pointer(x, y, Pointer::Motion);
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    let drop = *ui.app().pointer.last().unwrap();
    assert_eq!(drop.event, Pointer::Release(Button::Primary));
    assert_eq!(
        (drop.origin, drop.region, drop.dragged),
        (Some(4), Some(4), true)
    );
    assert_eq!(ui.app().opened, [4], "a drag back to its start is no click");

    // Outside a capture, origin is None and dragged false.
    ui.pointer(x, y, Pointer::Motion);
    let hover = *ui.app().pointer.last().unwrap();
    assert_eq!((hover.origin, hover.dragged), (None, false));
}

#[test]
fn the_distance_is_logical() {
    let size = Size {
        width: SIZE.width * 2,
        height: SIZE.height * 2,
    };
    let mut ui = ui_with(Board::default(), "en", size);
    ui.set_scale(200);
    let (x, y) = ui.semantics()[7].bounds.center();
    let (x, y) = ui.to_buffer(x, y);
    // 8 buffer pixels at 200 % are 4 logical pixels: still a click.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x + 8, y, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().opened, [4]);
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x + 9, y, Pointer::Release(Button::Primary));
    assert_eq!(ui.app().opened, [4]);
}

#[test]
fn esc_leave_and_reset_cancel_a_drag() {
    let mut ui = ui();
    let (x, y) = cell_center(0);
    let events = |ui: &Ui<Board>| ui.app().pointer.iter().map(|p| p.event).collect::<Vec<_>>();

    // Esc: the canvas hears Cancel at the last position; the key goes no
    // further, and the release that follows is a plain hover release.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x + 30, y, Pointer::Motion);
    tap(&mut ui, scancode::ESCAPE);
    let cancel = *ui.app().pointer.last().unwrap();
    assert_eq!(cancel.event, Pointer::Cancel);
    assert_eq!((cancel.origin, cancel.dragged), (Some(0), true));
    assert!((cancel.x - 0.805).abs() < 0.01, "last position: {cancel:?}");
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    let release = *ui.app().pointer.last().unwrap();
    assert_eq!((release.origin, release.dragged), (None, false));
    assert!(ui.app().opened.is_empty());

    // Leaving the window during a drag cancels it; Leave itself is for
    // hovering.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Leave);
    assert_eq!(events(&ui).last(), Some(&Pointer::Cancel));

    // An input reset (code 0) cancels too.
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.key(0, false);
    assert_eq!(events(&ui).last(), Some(&Pointer::Cancel));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert!(ui.app().opened.is_empty());

    // Esc without a drag still reaches the app.
    let before = ui.app().pointer.len();
    tap(&mut ui, scancode::ESCAPE);
    assert_eq!(ui.app().pointer.len(), before);
}

fn pixel(pixels: &[[u8; 4]], width: usize, x: i32, y: i32) -> [u8; 3] {
    let p = pixels[y as usize * width + x as usize];
    [p[0], p[1], p[2]]
}

#[test]
fn shapes_follow_the_theme_and_the_board_fills_the_window() {
    let mut ui = ui();
    let (x, y) = cell_center(4);
    click(&mut ui, x, y, Button::Secondary); // flag: a red circle
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    let night = Palette::NIGHT;
    // The margin shows the window background, the board its surface.
    assert_eq!(pixel(&pixels, SIZE.width, 5, 100), night.background);
    assert_eq!(pixel(&pixels, SIZE.width, 22, 24), night.surface);
    // Inside cell 0: a raised square.
    let (cx, cy) = cell_center(0);
    assert_eq!(
        pixel(&pixels, SIZE.width, cx, cy - 20),
        night.surface_raised
    );
    // Cell 4 is flagged: the error role, and it has the accent focus ring.
    assert_eq!(pixel(&pixels, SIZE.width, x - 20, y), night.error);
    assert_eq!(pixel(&pixels, SIZE.width, x - 49, y), night.accent);

    // Another theme: the same drawing in its colours.
    let day = Palette {
        background: [250, 250, 250],
        surface: [230, 230, 230],
        surface_raised: [200, 200, 210],
        error: [200, 0, 0],
        accent: [0, 90, 200],
        ..night
    };
    ui.set_palette(day);
    ui.paint(&mut pixels);
    assert_eq!(pixel(&pixels, SIZE.width, 5, 100), day.background);
    assert_eq!(pixel(&pixels, SIZE.width, cx, cy - 20), day.surface_raised);
    assert_eq!(pixel(&pixels, SIZE.width, x - 20, y), day.error);
}

#[test]
fn the_board_scales_with_the_output_and_the_pointer_follows() {
    // 200 %: twice the buffer for the same logical window.
    let size = Size {
        width: SIZE.width * 2,
        height: SIZE.height * 2,
    };
    let mut ui = ui_with(Board::default(), "en", size);
    ui.set_scale(200);
    // Bounds stay logical.
    assert_eq!(ui.semantics()[8].bounds.x, 220);
    let (x, y) = ui.semantics()[8].bounds.center();
    let (x, y) = ui.to_buffer(x, y);
    click(&mut ui, x, y, Button::Primary);
    assert_eq!(ui.app().opened, [5]);
    let mut pixels = vec![[0; 4]; size.width * size.height];
    ui.paint(&mut pixels);
    assert_eq!(
        pixel(&pixels, size.width, x, y - 40),
        Palette::NIGHT.surface_raised
    );
}

#[test]
fn stretch_fills_both_axes() {
    let board = Board {
        fit: Some(Fit::Stretch),
        ..Board::default()
    };
    let ui = ui_with(board, "en", SIZE);
    let nodes = ui.semantics();
    // 340 / 3 per column, 200 / 2 per row; no margin.
    assert_eq!((nodes[3].bounds.x, nodes[3].bounds.y), (0, 22));
    let last = nodes[8].bounds;
    assert_eq!(last.x + last.width, 340);
    assert_eq!(last.y + last.height, 222);
}

#[test]
fn images_are_drawn_scaled() {
    // A 2 x 1 image: left pixel red, right pixel half-transparent blue.
    let image = Image::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]).unwrap();
    assert!(Image::from_rgba(2, 2, vec![0; 3]).is_none());
    let board = Board {
        image: Some(image),
        ..Board::default()
    };
    let mut ui = ui_with(board, "en", SIZE);
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    // Cell 0 (20..120, 22..122) shows the image: red left, blue-ish right.
    let left = pixel(&pixels, SIZE.width, 30, 72);
    let right = pixel(&pixels, SIZE.width, 110, 72);
    assert_eq!(left, [255, 0, 0]);
    assert!(right[2] > 120 && right[0] < 40, "{right:?}");
}

#[test]
fn a_canvas_without_regions_or_handlers_is_not_focusable() {
    struct Picture;
    impl App for Picture {
        type Message = ();
        fn title(&self) -> Text {
            Text::data("Picture") // i18n: data (test)
        }
        fn update(&mut self, _: ()) -> Task {
            Task::None
        }
        fn view(&self) -> Element<'_, ()> {
            canvas(1.0, 1.0)
                .fill_rect(0.0, 0.0, 1.0, 1.0, Role::Accent)
                .into()
        }
    }
    let mut ui = Ui::new(
        Picture,
        Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        Size {
            width: 50,
            height: 50,
        },
    )
    .unwrap();
    ui.key(scancode::TAB, true);
    assert_eq!(ui.focused(), None);
    let mut pixels = vec![[0; 4]; 50 * 50];
    ui.paint(&mut pixels);
    assert_eq!(pixel(&pixels, 50, 25, 25), Palette::NIGHT.accent);
    assert_eq!(ui.semantics()[1].role, SemanticRole::Canvas);
}

/// A canvas whose shapes and text reach far past its edges, alone in its
/// window or between labels in a row, so it does not span the window.
struct Overflow {
    framed: bool,
    shapes: bool,
}

impl App for Overflow {
    type Message = ();
    fn title(&self) -> Text {
        Text::data("Overflow") // i18n: data (test)
    }
    fn update(&mut self, _: ()) -> Task {
        Task::None
    }
    fn view(&self) -> Element<'_, ()> {
        let mut board = canvas(2.0, 2.0)
            .name(Text::data("Overflow")) // i18n: data (test)
            .fit(Fit::Stretch)
            .background(Role::Surface);
        if self.shapes {
            let image = Image::from_rgba(1, 1, vec![0, 200, 0, 255]).unwrap();
            board = board
                .circle(0.0, 0.0, 1.5, Role::Error)
                .stroke_path(
                    path().move_to(-4.0, 1.0).line_to(6.0, 1.0),
                    0.3,
                    Role::Accent,
                )
                .image(1.5, -1.0, 2.0, 4.0, &image)
                .text(
                    -2.0,
                    1.4,
                    6.0,
                    1.0,
                    Text::data("WWWWWWWWWW"), // i18n: data (test)
                    TextStyle::new(1.0, Role::Text),
                );
        }
        if !self.framed {
            return board.into();
        }
        column(vec![
            label(Text::data("Above")), // i18n: data (test)
            row(vec![
                label(Text::data("Left")), // i18n: data (test)
                board.into(),
                label(Text::data("Right")), // i18n: data (test)
            ]),
            label(Text::data("Below")), // i18n: data (test)
        ])
    }
}

fn overflow(framed: bool, shapes: bool, size: Size) -> (Vec<[u8; 4]>, toren_gui::app::Rect) {
    let mut ui = Ui::new(
        Overflow { framed, shapes },
        Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        size,
    )
    .unwrap();
    let rect = ui
        .semantics()
        .iter()
        .find(|n| n.role == SemanticRole::Canvas)
        .unwrap()
        .bounds;
    let mut pixels = vec![[0; 4]; size.width * size.height];
    ui.paint(&mut pixels);
    (pixels, rect)
}

/// GUI-123: a canvas is painted straight into the window frame (no buffer
/// of its own), clipped to its rectangle exactly as before: the same pixels
/// inside, nothing outside.
#[test]
fn a_canvas_is_clipped_to_its_rectangle() {
    let size = Size {
        width: 400,
        height: 300,
    };
    let (framed, rect) = overflow(true, true, size);
    let (plain, _) = overflow(true, false, size);
    assert!(rect.x > 0 && rect.y > 0, "{rect:?}");
    assert!(
        rect.x + rect.width < 400 && rect.y + rect.height < 300,
        "{rect:?}"
    );
    let inside = |x: usize, y: usize| {
        (rect.x as usize..(rect.x + rect.width) as usize).contains(&x)
            && (rect.y as usize..(rect.y + rect.height) as usize).contains(&y)
    };
    for y in 0..size.height {
        for x in 0..size.width {
            if !inside(x, y) {
                assert_eq!(
                    framed[y * size.width + x],
                    plain[y * size.width + x],
                    "({x}, {y})"
                );
            }
        }
    }
    // The same canvas alone in a window its size draws the same pixels, to
    // within one level: tiny-skia's anti-aliasing where a shape crosses the
    // clip edge (a mask now, the buffer's edge before) may round apart. (A
    // slanted line cut at another edge lands a fraction of a pixel apart,
    // so the line here is level.)
    let alone = Size {
        width: rect.width as usize,
        height: rect.height as usize,
    };
    let (solo, solo_rect) = overflow(false, true, alone);
    assert_eq!(
        (solo_rect.width, solo_rect.height),
        (rect.width, rect.height)
    );
    for y in 0..alone.height {
        for x in 0..alone.width {
            let at = (y + rect.y as usize) * size.width + x + rect.x as usize;
            let (a, b) = (framed[at], solo[y * alone.width + x]);
            let close = a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(close, "({x}, {y}): {a:?} {b:?}");
        }
    }
    // Everything drew: red, accent, green and text pixels inside.
    let night = Palette::NIGHT;
    let has = |rgb: [u8; 3]| solo.iter().any(|p| [p[0], p[1], p[2]] == rgb);
    assert!(has(night.error) && has(night.accent) && has([0, 200, 0]));
}

#[test]
fn a_repaint_covers_little_more_than_the_change() {
    let mut ui = ui();
    let mut frame = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut frame);
    let (x, y) = cell_center(4);
    click(&mut ui, x, y, Button::Secondary);
    let changed = ui.repaint(&mut frame).unwrap();
    // The flagged cell and its focus ring, 100 pixels wide.
    assert!(changed.width <= 110 && changed.height <= 110, "{changed:?}");
    assert!(changed.x as i32 <= x && changed.y as i32 <= y);
}

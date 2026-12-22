// SPDX-License-Identifier: MIT OR Apache-2.0
//! The check box: a button that flips an option, announced with its state
//! and drawn with a box that is filled when ticked.

use toren_gui::Size;
use toren_gui::app::{
    App, Element, Environment, Layout, MsgId, Palette, SemanticRole, Task, Text, Ui, checkbox,
    column,
};

const EN: &str = "title = Options\nkeep = Keep it\n";

#[derive(Default)]
struct Options {
    keep: bool,
}

#[derive(Clone, Debug)]
enum Msg {
    Flip,
}

impl App for Options {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(MsgId("title"))
    }

    fn update(&mut self, Msg::Flip: Msg) -> Task {
        self.keep = !self.keep;
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            checkbox(Text::id(MsgId("keep")), self.keep).on_press(Msg::Flip),
        ])
        .padding(8)
    }
}

const SIZE: Size = Size {
    width: 200,
    height: 80,
};

fn ui() -> Ui<Options> {
    Ui::new(
        Options::default(),
        Environment {
            language: "en",
            translations: &[("en", EN)],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap()
}

#[test]
fn a_check_box_is_announced_with_its_state_and_flips_with_space() {
    let mut ui = ui();
    let node = &ui.semantics()[1];
    assert_eq!(
        (node.role, node.name.as_str(), node.checked),
        (SemanticRole::CheckBox, "Keep it", Some(false))
    );
    // Tab to it, Space ticks it, Space again clears it.
    for (code, pressed) in [(0x0f, true), (0x0f, false), (0x39, true), (0x39, false)] {
        ui.key(code, pressed);
    }
    assert!(ui.app().keep);
    assert_eq!(ui.semantics()[1].checked, Some(true));
    assert!(ui.semantics()[1].focused);
    // Everything else has no check state.
    assert_eq!(ui.semantics()[0].checked, None);
}

#[test]
fn the_box_is_filled_only_when_ticked() {
    let mut ui = ui();
    let bounds = ui.semantics()[1].bounds;
    let mut pixels = vec![[0u8; 4]; SIZE.width * SIZE.height];
    let accent = {
        let [r, g, b] = Palette::NIGHT.accent;
        [r, g, b, 255]
    };
    // The middle of the box: 8 px padding in, half a line (22 px) down.
    let (x, y) = (bounds.x + 8 + 11, bounds.y + bounds.height / 2);
    let at = |pixels: &[[u8; 4]]| pixels[y as usize * SIZE.width + x as usize];
    ui.paint(&mut pixels);
    assert_ne!(at(&pixels), accent);
    ui.key(0x0f, true);
    ui.key(0x0f, false);
    ui.key(0x39, true);
    ui.key(0x39, false);
    ui.paint(&mut pixels);
    assert_eq!(at(&pixels), accent);
}

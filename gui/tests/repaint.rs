// SPDX-License-Identifier: MIT OR Apache-2.0
//! `Ui::repaint` (GUI-133): only what changed is painted, and the frame is
//! the one a whole paint gives.

use toren_gui::Size;
use toren_gui::app::{
    App, Button, Element, Environment, Image, KeyEvent, Layout, Paint, Palette, Pointer, Rect,
    Role, Task, Text, TextStyle, Ui, button, canvas, column, label, path, scancode,
};

fn environment() -> Environment<'static> {
    Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    }
}

/// A repaint next to a whole paint of the same state: the pixels outside
/// the returned rectangle were not touched, and both frames look the same.
fn repaint_like_paint<A: App>(ui: &mut Ui<A>, frame: &mut [[u8; 4]], size: Size) -> Rect {
    let before = frame.to_vec();
    let changed = ui.repaint(frame).unwrap_or_default();
    let (x, y) = (changed.x as usize, changed.y as usize);
    let (right, bottom) = (x + changed.width as usize, y + changed.height as usize);
    let mut whole = vec![[0; 4]; frame.len()];
    ui.paint(&mut whole);
    for (at, (new, all)) in frame.iter().zip(&whole).enumerate() {
        let (px, py) = (at % size.width, at / size.width);
        // A shape that the rectangle cuts is drawn aside, where its edge may
        // round another way: a trace no eye sees, gone with the next paint.
        let near = new.iter().zip(all).all(|(a, b)| a.abs_diff(*b) <= 8);
        assert!(near, "pixel {px},{py}: {new:?}, not {all:?} ({changed:?})");
        if !((x..right).contains(&px) && (y..bottom).contains(&py)) {
            assert_eq!(*new, before[at], "outside: {px},{py}");
        }
    }
    changed
}

/// Shapes of every kind that move, come, go and change places.
struct Pieces {
    step: u32,
    image: Image,
}

impl App for Pieces {
    type Message = ();

    fn title(&self) -> Text {
        Text::data("Pieces") // i18n: data (test)
    }

    fn update(&mut self, (): ()) -> Task {
        self.step += 1;
        Task::None
    }

    fn key(&self, _: &KeyEvent) -> Option<()> {
        Some(())
    }

    fn view(&self) -> Element<'_, ()> {
        // A small generator: every step draws from it anew.
        let mut seed = self.step / 2 * 7919 + 17;
        let mut next = move |range: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((seed >> 16) % range) as f32
        };
        let mut board = canvas(100.0, 80.0).background(Paint::role(Role::Surface).alpha(200));
        let moving = self.step % 9;
        for i in 0..18u32 {
            let (x, y, s) = (next(100) - 5.0, next(80) - 5.0, 3.0 + next(14));
            // One piece at a time moves; in odd steps nothing does.
            let x = if i == moving && self.step.is_multiple_of(2) {
                x + 11.0
            } else {
                x
            };
            let paint = Paint::rgb([(i * 13) as u8, 200, (i * 29) as u8]).alpha(160);
            let line = path()
                .move_to(x, y)
                .quad_to(x + s, y - s, x + s, y + s)
                .cubic_to(x, y, x - s, y + s, x - 2.0, y)
                .close();
            board = match i % 9 {
                0 => board.fill_rect(x, y, s, s, paint),
                1 => board.stroke_rect(x, y, s, s, 1.5, paint),
                2 => board.rounded_rect(x, y, s, s, 2.0, paint),
                3 => board.line(x, y, x + s, y + 1.0, 0.1, paint),
                4 => board.circle(x, y, s / 2.0, paint),
                5 => board.stroke_circle(x, y, s / 2.0, 1.0, paint),
                6 => board.fill_path(line, paint),
                7 => board.stroke_path(line, 0.7, paint),
                _ if i < 9 => board.image(x, y, s, s, &self.image),
                _ => {
                    let text = format!("Åg{}", i * self.step.div_ceil(3));
                    board.text(x, y, s, s, Text::data(text), TextStyle::new(6.0, paint))
                }
            };
        }
        column(vec![
            label(Text::data(format!("Step {}", self.step / 4))),
            Element::from(board),
            button(Text::data("Next")).on_press(()), // i18n: data (test)
        ])
    }
}

#[test]
fn a_repaint_equals_a_whole_paint() {
    let image = Image::from_rgba(2, 2, [255, 0, 0, 255, 0, 0, 255, 128].repeat(2)).unwrap();
    for scale in [100, 150] {
        let size = Size {
            width: 420,
            height: 360,
        };
        let app = Pieces {
            step: 0,
            image: image.clone(),
        };
        let mut ui = Ui::new(app, environment(), size).unwrap();
        ui.set_scale(scale);
        let mut frame = vec![[9; 4]; size.width * size.height];
        assert_eq!(repaint_like_paint(&mut ui, &mut frame, size).height, 360);
        assert_eq!(ui.repaint(&mut frame), None);
        for step in 0..40 {
            match step {
                // Focus travels, a button is held, the theme changes.
                11..=13 => ui.key(scancode::TAB, true),
                20 => ui.pointer(210, 345, Pointer::Press(Button::Primary)),
                21 => ui.pointer(210, 345, Pointer::Release(Button::Primary)),
                30 => ui.set_palette(Palette {
                    surface: [1, 2, 3],
                    ..Palette::NIGHT
                }),
                _ => {
                    ui.key(0x1e, true);
                    ui.key(0x1e, false);
                }
            }
            repaint_like_paint(&mut ui, &mut frame, size);
        }
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std, no_main)]
extern crate alloc;
mod game;
mod msg {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}
#[cfg(not(target_os = "none"))]
fn main() {
    let _ = (Scanner::new(0), LANGS);
}
use alloc::{string::ToString, vec};
use game::{Field, Phase};
use toren_gui::app::*;
const LANGS: &[(&str, &str)] = &[
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];
#[cfg(target_os = "none")]
libtoren::entry!(start);
#[cfg(target_os = "none")]
fn start(start: libtoren::startup::Startup<'_>) -> u32 {
    toren_app::run(start, "echo-grid", Scanner::new(0), LANGS)
}
fn now() -> u64 {
    #[cfg(target_os = "none")]
    {
        libtoren::clock_get().unwrap_or_default()
    }
    #[cfg(not(target_os = "none"))]
    {
        42
    }
}
#[derive(Clone)]
enum Action {
    Mode(usize),
    Toggle,
    Click(usize),
    Probe(bool),
    Move(isize, isize),
}
struct Scanner {
    board: Field,
    mode: usize,
    cursor: usize,
    mark: bool,
    keyboard: bool,
    start: u64,
    seconds: u64,
}
impl Scanner {
    fn new(mode: usize) -> Self {
        Self {
            board: Field::new(mode, now()),
            mode,
            cursor: 0,
            mark: false,
            keyboard: false,
            start: 0,
            seconds: 0,
        }
    }
}
impl App for Scanner {
    type Message = Action;
    fn title(&self) -> Text {
        Text::id(msg::TITLE)
    }
    fn window(&self) -> WindowSpec {
        WindowSpec::new(780, 560).min(540, 410)
    }
    fn key(&self, e: &KeyEvent) -> Option<Action> {
        if !e.pressed {
            return None;
        }
        Some(match e.key {
            Key::Named(Named::ArrowUp) => Action::Move(0, -1),
            Key::Named(Named::ArrowDown) => Action::Move(0, 1),
            Key::Named(Named::ArrowLeft) => Action::Move(-1, 0),
            Key::Named(Named::ArrowRight) => Action::Move(1, 0),
            Key::Named(Named::Enter) | Key::Character(' ') => Action::Probe(false),
            Key::Character('f') => Action::Probe(true),
            Key::Character('r') => Action::Mode(self.mode),
            Key::Character(c @ '1'..='3') => Action::Mode(c as usize - '1' as usize),
            _ => return None,
        })
    }
    fn update(&mut self, a: Action) -> Task {
        let time = now();
        let phase = self.board.phase;
        if matches!(a, Action::Toggle | Action::Click(_)) {
            self.keyboard = false;
        }
        match a {
            Action::Mode(m) => {
                *self = Self::new(m);
                return Task::None;
            }
            Action::Toggle => self.mark ^= true,
            Action::Click(i) => {
                self.cursor = i;
                self.board.play(i, self.mark)
            }
            Action::Probe(m) => self.board.play(self.cursor, m),
            Action::Move(dx, dy) => {
                self.keyboard = true;
                let w = self.board.width;
                let x = (self.cursor % w).saturating_add_signed(dx).min(w - 1);
                let y = (self.cursor / w)
                    .saturating_add_signed(dy)
                    .min(self.board.height - 1);
                self.cursor = y * w + x;
            }
        }
        if phase == Phase::Ready {
            self.start = time
        }
        if phase == Phase::Running {
            self.seconds = time.saturating_sub(self.start) / 1_000_000_000
        }
        Task::None
    }
    fn view(&self) -> Element<Action> {
        let b = &self.board;
        let (status, color) = match b.phase {
            Phase::Ready => (msg::READY, Role::TextBright),
            Phase::Running => (msg::RUNNING, Role::Accent),
            Phase::Hit => (msg::HIT, Role::Error),
            Phase::Clear => (msg::CLEAR, Role::Ok),
        };
        let marks = b.cells.iter().filter(|c| c.marked).count();
        let mut controls: alloc::vec::Vec<_> = [msg::SMALL, msg::MEDIUM, msg::LARGE]
            .into_iter()
            .enumerate()
            .map(|(i, id)| button(Text::id(id)).on_press(Action::Mode(i)))
            .collect();
        controls.push(button(Text::id(msg::RESET)).on_press(Action::Mode(self.mode)));
        controls.push(
            button(Text::id(if self.mark { msg::PROBE } else { msg::MARK }))
                .on_press(Action::Toggle),
        );
        let cells = b
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let selected = i == self.cursor;
                let pick = |a, b| Text::id(if selected { a } else { b });
                let tile = if c.charge && matches!(b.phase, Phase::Hit | Phase::Clear) {
                    label(Text::id(msg::CHARGE)).color(color)
                } else if c.open {
                    let t = match c.count {
                        0 => pick(msg::SELECTED_EMPTY, msg::EMPTY),
                        n if selected => Text::id(msg::SELECTED_COUNT).with("n", n.to_string()),
                        n => Text::data(n.to_string()),
                    };
                    label(t).color(if selected {
                        Role::TextBright
                    } else {
                        match c.count {
                            0 => Role::TextDim,
                            1 => Role::Accent,
                            2 => Role::Ok,
                            _ => Role::Warning,
                        }
                    })
                } else {
                    let t = if c.marked {
                        pick(msg::SELECTED_FLAG, msg::FLAG)
                    } else {
                        pick(msg::CURSOR, msg::COVERED)
                    };
                    button(t).on_press(Action::Click(i))
                };
                tile.size(TextSize::Small)
            })
            .collect();
        let content = column(vec![
            row(controls).spacing(4).length(Length::Fixed(34)),
            row(vec![
                label(Text::id(status)).color(color).status(),
                label(Text::id(msg::CHARGES)),
                label(Text::data(
                    (b.charges as isize - marks as isize).to_string(),
                ))
                .color(Role::Warning),
                label(Text::id(msg::TIME)),
                label(Text::data(self.seconds.to_string())).color(Role::Accent),
            ])
            .length(Length::Fixed(28)),
            grid(b.width as u32, cells).spacing(2).fill(),
            label(Text::id(msg::HELP))
                .color(Role::TextDim)
                .size(TextSize::Small),
        ])
        .spacing(4)
        .padding(6);
        // Moving the scanner must release button focus or Enter repeats the last click.
        // A distinct tree path gives keyboard navigation its own focus context.
        if self.keyboard {
            column(vec![content.fill()])
        } else {
            content
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use toren_gui::Size;
    fn ui(scale: usize, mode: usize) -> Ui<Scanner> {
        let mut ui = Ui::new(
            Scanner::new(mode),
            Environment {
                language: "en",
                translations: LANGS,
                keyboard: Layout::Us,
                palette: Palette::NIGHT,
                fonts: vec![],
            },
            Size {
                width: 780 * scale / 100,
                height: 560 * scale / 100,
            },
        )
        .unwrap();
        ui.set_scale(scale as u32);
        ui
    }
    fn press(ui: &mut Ui<Scanner>, code: u16) {
        ui.key(code, true);
        ui.key(code, false)
    }
    #[test]
    fn keyboard() {
        for key in [28, 57] {
            let mut u = ui(100, 0);
            press(&mut u, 333);
            assert_eq!(u.app().cursor, 1);
            press(&mut u, 33);
            assert!(u.app().board.cells[1].marked);
            press(&mut u, 33);
            press(&mut u, key);
            assert!(u.app().board.cells[1].open);
        }
    }
    #[test]
    fn mouse_mode_and_restart() {
        let mut u = ui(100, 0);
        for name in ["Mark", "+", "Probe"] {
            let r = u
                .semantics()
                .into_iter()
                .find(|n| n.name == name)
                .unwrap()
                .bounds;
            for event in [Pointer::Press, Pointer::Release] {
                u.pointer(
                    (r.x + r.width / 2) as i32,
                    (r.y + r.height / 2) as i32,
                    event,
                )
            }
        }
        assert!(u.app().board.cells[0].marked);
        press(&mut u, 333);
        press(&mut u, 28);
        assert!(u.app().board.cells[1].open);
        press(&mut u, 19);
        assert_eq!(u.app().board.phase, Phase::Ready);
    }
    #[test]
    fn scales() {
        for s in [100, 125, 150] {
            let mut u = ui(s, 2);
            u.set_language("sv").unwrap();
            assert_eq!(u.language(), "sv");
            let mut pixels = vec![[0; 4]; (780 * s / 100) * (560 * s / 100)];
            u.paint(&mut pixels);
            let nodes = u.semantics();
            let tiles: alloc::vec::Vec<_> = nodes.iter().filter(|n| n.name == "·").collect();
            assert_eq!(tiles.len(), 479);
            let last = tiles.last().unwrap().bounds;
            assert!(
                last.width > 0
                    && last.height > 0
                    && (last.x + last.width) as usize <= 780
                    && (last.y + last.height) as usize <= 560
            );
            for event in [Pointer::Press, Pointer::Release] {
                u.pointer(
                    ((last.x + last.width / 2) as usize * s / 100) as i32,
                    ((last.y + last.height / 2) as usize * s / 100) as i32,
                    event,
                )
            }
            assert!(u.app().board.cells[479].open)
        }
    }
}

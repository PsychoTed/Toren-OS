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
mod display;
use alloc::vec::Vec;
use core::time::Duration;
#[derive(Clone)]
enum Action {
    Mode(usize),
    Focus(u32),
    Play(usize, bool),
    Move(isize, isize),
    Tick(Duration),
}
struct Scanner {
    board: Field,
    mode: usize,
    cursor: usize,
    seconds: u64,
}
impl Scanner {
    fn new(mode: usize) -> Self {
        Self {
            board: Field::new(mode, now()),
            mode,
            cursor: 0,
            seconds: 0,
        }
    }
}
impl App for Scanner {
    type Message = Action;
    fn title(&self) -> Text {
        Text::id(msg::ECHO_GRID_TITLE)
    }
    fn window(&self) -> WindowSpec {
        WindowSpec::new(940, 630).min(620, 420)
    }
    fn timers(&self) -> Vec<Timer<Action>> {
        if self.board.phase == Phase::Running {
            vec![stopwatch("clock", Duration::from_secs(1), Action::Tick)]
        } else {
            Vec::new()
        }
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
            Key::Named(Named::Enter) | Key::Character(' ') => Action::Play(self.cursor, false),
            Key::Character('f' | 'F') => Action::Play(self.cursor, true),
            Key::Character('r' | 'R') => Action::Mode(self.mode),
            Key::Character(c @ '1'..='3') => Action::Mode(c as usize - '1' as usize),
            _ => return None,
        })
    }
    fn update(&mut self, a: Action) -> Task {
        match a {
            Action::Mode(m) => *self = Self::new(m),
            Action::Tick(t) => {
                self.seconds = t.as_secs();
                return Task::None;
            }
            Action::Focus(i) => {
                if i < self.board.cells.len() as u32 {
                    self.cursor = i as usize
                }
                return Task::None;
            }
            Action::Play(i, mark) => {
                self.cursor = i;
                self.board.play(i, mark)
            }
            Action::Move(dx, dy) => {
                let w = self.board.width;
                let x = (self.cursor % w).saturating_add_signed(dx).min(w - 1);
                let y = (self.cursor / w)
                    .saturating_add_signed(dy)
                    .min(self.board.height - 1);
                self.cursor = y * w + x;
            }
        }
        Task::FocusRegion("scanner", self.cursor as u32)
    }
    fn view(&self) -> Element<'_, Action> {
        display::draw(self)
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
                width: 940 * scale / 100,
                height: 630 * scale / 100,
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
        for key in [scancode::ENTER, scancode::SPACE] {
            let mut u = ui(100, 0);
            press(&mut u, scancode::ARROW_RIGHT);
            assert_eq!(u.app().cursor, 1);
            press(&mut u, 33);
            assert!(u.app().board.cells[1].marked);
            press(&mut u, 33);
            press(&mut u, key);
            assert!(u.app().board.cells[1].open);
        }
    }
    fn click(u: &mut Ui<Scanner>, name: &str, button: Button) {
        let (x, y) = u
            .semantics()
            .iter()
            .find(|n| n.name == name)
            .unwrap()
            .bounds
            .center();
        let (x, y) = u.to_buffer(x, y);
        u.pointer(x, y, Pointer::Press(button));
        u.pointer(x, y, Pointer::Release(button));
    }
    #[test]
    fn mouse_and_restart() {
        let mut u = ui(100, 0);
        click(&mut u, "Row 1, column 1, covered", Button::Secondary);
        assert!(u.app().board.cells[0].marked);
        press(&mut u, scancode::ARROW_RIGHT);
        press(&mut u, scancode::ENTER);
        assert!(u.app().board.cells[1].open);
        click(&mut u, "Restart", Button::Primary);
        assert_eq!(u.app().board.phase, Phase::Ready);
        assert_eq!(u.focused_region(), Some(0));
    }
    #[test]
    fn uppercase_shortcuts_and_help() {
        for code in [58, scancode::LEFT_SHIFT] {
            let mut u = ui(100, 0);
            u.key(code, true);
            press(&mut u, 33);
            assert!(u.app().board.cells[0].marked);
            press(&mut u, 19);
            assert!(!u.app().board.cells[0].marked);
            u.key(code, false);
            for (lang, _) in LANGS {
                u.set_language(lang).unwrap();
                assert!(u.semantics().iter().any(|n| n.name.contains("1–3")
                    && n.name.contains("R ")
                    && n.name.contains("F ")))
            }
        }
    }
    #[test]
    fn timer_follows_play() {
        let mut u = ui(100, 0);
        u.tick(Duration::from_secs(8));
        assert_eq!(u.next_timer(), None);
        press(&mut u, scancode::SPACE);
        u.tick(Duration::from_secs(11));
        assert_eq!(u.app().seconds, 3);
        let i = u.app().board.cells.iter().position(|c| c.charge).unwrap();
        let name = alloc::format!("Row {}, column {}, covered", i / 9 + 1, i % 9 + 1);
        click(&mut u, &name, Button::Primary);
        assert_eq!(u.app().board.phase, Phase::Hit);
        assert_eq!(u.next_timer(), None);
        u.tick(Duration::from_secs(15));
        assert_eq!(u.app().seconds, 3);
        press(&mut u, 19);
        assert_eq!(u.app().seconds, 0);
    }
    #[test]
    fn wide_progress_and_restart() {
        let mut u = ui(100, 2);
        press(&mut u, scancode::SPACE);
        let b = &u.app().board;
        let progress =
            100 * b.cells.iter().filter(|c| c.open).count() / (b.cells.len() - b.charges);
        u.set_language("sv").unwrap();
        assert!(
            u.semantics()
                .iter()
                .any(|n| n.name == alloc::format!("Utforskat {progress} %"))
        );
        click(&mut u, "Börja om", Button::Primary);
        assert_eq!(u.app().mode, 2);
        assert_eq!(u.app().board.phase, Phase::Ready);
        assert!(u.semantics().iter().any(|n| n.name == "Utforskat 0 %"));
    }
    #[test]
    fn excess_marks_do_not_underflow() {
        let mut u = ui(100, 0);
        for i in 0..11 {
            let name = alloc::format!("Row {}, column {}, covered", i / 9 + 1, i % 9 + 1);
            click(&mut u, &name, Button::Secondary);
        }
        assert_eq!(u.app().board.cells.iter().filter(|c| c.marked).count(), 11);
        assert!(
            u.semantics()
                .iter()
                .any(|n| n.name == "Charges remaining 0")
        );
    }
    #[test]
    fn scales() {
        for s in [100, 125, 150] {
            let mut u = ui(s, 2);
            u.set_language("sv").unwrap();
            assert_eq!(u.language(), "sv");
            let mut pixels = vec![[0; 4]; (940 * s / 100) * (630 * s / 100)];
            u.paint(&mut pixels);
            let nodes = u.semantics();
            let tiles: Vec<_> = nodes
                .iter()
                .filter(|n| n.role == SemanticRole::Cell)
                .collect();
            assert_eq!(tiles.len(), 480);
            let last = tiles.last().unwrap().bounds;
            assert!(
                last.width > 0
                    && last.height > 0
                    && last.x + last.width <= 940
                    && last.y + last.height <= 630
            );
            click(&mut u, "Rad 16, kolumn 30, outforskad", Button::Secondary);
            assert!(u.app().board.cells[479].marked);
            click(&mut u, "Rad 16, kolumn 30, markerad", Button::Secondary);
            click(&mut u, "Rad 16, kolumn 30, outforskad", Button::Primary);
            assert!(u.app().board.cells[479].open);
            assert!(
                u.semantics()
                    .iter()
                    .any(|n| n.name == "Rad 16, kolumn 30, tom")
            );
        }
    }
}

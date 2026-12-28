// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with the file dialog and the thread that plays acted out.

use crate::player::{Deck, Order, Phase, Player, State, Trouble, time};
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{
    Button, Environment, FileAccess, FileError, Layout, Palette, PickError, PickedFile, Pointer,
    SemanticRole, Ui,
};

const SIZE: Size = Size {
    width: 520,
    height: 260,
};
const CTRL: u16 = 0x1d;
const O: u16 = 0x18;
const SPACE: u16 = 0x39;
const LEFT: u16 = 0x14b;
const RIGHT: u16 = 0x14d;
const HOME: u16 = 0x147;
const SECOND: u64 = 48_000;

struct File;

impl FileAccess for File {
    fn read(&self, _: usize) -> Result<Vec<u8>, FileError> {
        panic!("the thread that plays reads")
    }
    fn replace(&self, _: &[u8]) -> Result<(), FileError> {
        panic!("a player changes nothing")
    }
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<(Vec<Order>, Option<State>)>>);

impl Deck for Fake {
    fn order(&mut self, order: Order) {
        self.0.borrow_mut().0.push(order);
    }
    fn state(&mut self) -> Option<State> {
        self.0.borrow_mut().1.take()
    }
}

struct Test {
    ui: Ui<Player<Fake>>,
    deck: Fake,
    now: Duration,
}

impl Test {
    fn new(language: &'static str) -> Self {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let deck = Fake::default();
        let ui = Ui::new(Player::new(deck.clone()), environment, SIZE).unwrap();
        let now = Duration::ZERO;
        Self { ui, deck, now }
    }

    fn press(&mut self, key: u16) {
        self.ui.key(key, true);
        self.ui.key(key, false);
    }

    fn open(&mut self, name: &str) {
        self.pick(Ok(PickedFile::new(name, File)));
    }

    /// Asks for the dialog and answers it.
    fn pick(&mut self, answer: Result<PickedFile, PickError>) {
        self.ui.key(CTRL, true);
        self.press(O);
        self.ui.key(CTRL, false);
        let wanted = self.ui.take_pick().unwrap();
        assert!(!wanted.save && !wanted.write);
        assert_eq!(wanted.extensions, ["wav", "mp3"]);
        self.ui.set_file_picked(answer);
    }

    /// The thread answers the last order.
    fn answer(&mut self, phase: Phase, position: u64, length: u64) {
        let order = self.last().number;
        self.say(order, phase, position, length);
    }

    fn say(&mut self, order: u32, phase: Phase, position: u64, length: u64) {
        self.deck.0.borrow_mut().1 = Some(State {
            order,
            phase,
            position,
            length,
        });
        for _ in 0..2 {
            self.now += Duration::from_millis(100);
            self.ui.tick(self.now);
        }
    }

    fn last(&self) -> Order {
        self.deck.0.borrow().0.last().unwrap().clone()
    }

    fn orders(&self) -> usize {
        self.deck.0.borrow().0.len()
    }

    fn names(&self, role: SemanticRole) -> Vec<String> {
        let nodes = self.ui.semantics();
        let nodes = nodes.iter().filter(|node| node.role == role);
        nodes.map(|node| node.name.to_string()).collect()
    }

    /// The bar's name.
    fn place(&self) -> String {
        self.names(SemanticRole::Canvas).concat()
    }

    fn shows(&self, role: SemanticRole, name: &str) -> bool {
        self.names(role).iter().any(|n| n == name)
    }
}

#[test]
fn a_picked_file_plays_at_once() {
    let mut test = Test::new("en");
    assert!(test.shows(
        SemanticRole::Label,
        "Open a sound file to play it (WAV or MP3)."
    ));
    test.press(SPACE);
    assert_eq!(test.orders(), 0);
    test.open("song.mp3");
    let order = test.last();
    assert!(order.playing && order.song.is_some() && order.seek == Some(0));
    assert_eq!(test.ui.title(), "song.mp3");
    test.answer(Phase::Playing, 65 * SECOND, 3725 * SECOND);
    assert_eq!(test.place(), "Position 1:05 of 1:02:05");
    assert!(test.shows(SemanticRole::Button, "Pause"));
}

#[test]
fn space_pauses_and_the_arrows_seek() {
    let mut test = Test::new("en");
    test.open("song.wav");
    test.answer(Phase::Playing, 7 * SECOND, 60 * SECOND);
    test.press(SPACE);
    let order = test.last();
    assert!(!order.playing && order.song.is_none() && order.seek.is_none());
    assert!(test.shows(SemanticRole::Button, "Play"));
    // An answer to the order before the pause.
    test.say(order.number - 1, Phase::Playing, 8 * SECOND, 60 * SECOND);
    assert!(test.shows(SemanticRole::Button, "Play"));
    test.answer(Phase::Paused, 7 * SECOND, 60 * SECOND);
    test.press(RIGHT);
    assert_eq!(test.last().seek, Some(12 * SECOND));
    assert!(!test.last().playing);
    test.press(LEFT);
    test.press(LEFT);
    test.press(LEFT);
    assert_eq!(test.last().seek, Some(0));
    test.answer(Phase::Paused, 58 * SECOND, 60 * SECOND);
    test.press(RIGHT);
    assert_eq!(test.last().seek, Some(60 * SECOND));
    test.press(HOME);
    assert_eq!(test.last().seek, Some(0));
    // At the end, the button starts again from the beginning.
    test.press(SPACE);
    test.answer(Phase::Ended, 60 * SECOND, 60 * SECOND);
    assert!(test.shows(SemanticRole::Button, "Play"));
    test.press(SPACE);
    assert!(test.last().playing && test.last().seek == Some(0));
}

#[test]
fn the_bar_seeks_where_it_is_let_go() {
    let mut test = Test::new("en");
    test.open("song.wav");
    test.answer(Phase::Playing, 0, 100 * SECOND);
    let nodes = test.ui.semantics();
    let bar = nodes.iter().find(|n| n.role == SemanticRole::Canvas);
    let bar = bar.unwrap().bounds;
    let y = bar.y as i32 + bar.height as i32 / 2;
    let at = |part: i32| bar.x as i32 + bar.width as i32 * part / 100;
    let orders = test.orders();
    test.ui.pointer(at(50), y, Pointer::Motion);
    test.ui.pointer(at(25), y, Pointer::Press(Button::Primary));
    test.ui.pointer(at(75), y, Pointer::Motion);
    // It shows where that would be, also while the song goes on.
    test.answer(Phase::Playing, SECOND, 100 * SECOND);
    assert!(test.place().starts_with("Position 1:1"), "{}", test.place());
    assert_eq!(test.orders(), orders);
    test.ui
        .pointer(at(75), y, Pointer::Release(Button::Primary));
    let seek = test.last().seek.unwrap();
    assert!(seek.abs_diff(75 * SECOND) < SECOND, "{seek}");
    assert!(test.last().playing);
}

#[test]
fn what_goes_wrong_is_said_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let mut test = Test::new(language);
        test.open("x.mp3");
        let mut said = Vec::new();
        for why in [
            Trouble::NotSound,
            Trouble::Unsupported,
            Trouble::Damaged,
            Trouble::NotRead,
        ] {
            test.open("x.mp3");
            test.answer(Phase::Failed(why), 0, 0);
            let status = test.names(SemanticRole::Status);
            assert!(status[0].contains("x.mp3"), "{status:?}");
            said.extend(status);
            // There is nothing to play.
            assert_eq!(test.place(), "");
        }
        said.sort();
        said.dedup();
        assert_eq!(said.len(), 4);
        for why in [Trouble::NoSound, Trouble::Busy] {
            test.open("x.mp3");
            test.answer(Phase::Failed(why), 0, SECOND);
            assert_eq!(test.names(SemanticRole::Status).len(), 1);
            // Perhaps it works later.
            test.press(SPACE);
            assert!(test.last().playing);
        }
    }
}

#[test]
fn a_dialog_that_fails_leaves_the_song_alone() {
    let mut test = Test::new("en");
    test.open("song.wav");
    test.answer(Phase::Playing, 0, SECOND);
    let orders = test.orders();
    test.pick(Err(PickError::Cancelled));
    assert_eq!(test.names(SemanticRole::Status).len(), 0);
    test.pick(Err(PickError::Failed));
    assert!(test.shows(SemanticRole::Status, "The file could not be opened."));
    assert_eq!(test.orders(), orders);
    assert_eq!(test.ui.title(), "song.wav");
}

#[test]
fn an_order_that_nobody_saw_is_not_lost() {
    let order = |number, song: bool, seek| Order {
        number,
        song: song.then(|| PickedFile::new("a", File)),
        playing: true,
        seek,
    };
    let both = order(2, false, None).after(order(1, true, Some(0)));
    assert!(both.number == 2 && both.song.is_some() && both.seek == Some(0));
    let both = order(2, false, Some(7)).after(order(1, true, Some(0)));
    assert!(both.song.is_some() && both.seek == Some(7));
    // A new song does not start where the old one was to go on.
    let both = order(2, true, None).after(order(1, false, Some(9)));
    assert_eq!(both.seek, None);
}

#[test]
fn times_are_written_as_on_a_clock() {
    assert_eq!(time(0), "0:00");
    assert_eq!(time(59 * SECOND + SECOND - 1), "0:59");
    assert_eq!(time(3600 * SECOND), "1:00:00");
}

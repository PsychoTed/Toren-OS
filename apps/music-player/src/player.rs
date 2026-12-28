// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: the song's name, where in it we are, and a button that plays and pauses.

use crate::ids;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Align, App, Button, CanvasPointer, Element, Fit, Header, Key, KeyEvent, Length, Modifiers,
    MsgId, Named, OpenFile, PickError, PickedFile, Pointer, Role, Task, Text, TextSize, Timer,
    WindowSpec, button, canvas, column, every, label, row,
};

/// Frames a second, as `toren-audio` counts.
const RATE: u64 = 48_000;
/// How far the arrow keys go.
const STEP: u64 = 5 * RATE;
const LOOK: Duration = Duration::from_millis(100);
const BUTTON_WIDTH: u32 = 120;
/// The bar's own units.
const BAR: (f32, f32) = (1000.0, 24.0);

/// What the thread that plays is told: always all of what is wanted, so that only the last order counts.
#[derive(Clone)]
pub struct Order {
    /// Counts the orders. The thread says which one its answer is for.
    pub number: u32,
    /// Another song.
    pub song: Option<PickedFile>,
    pub playing: bool,
    /// Go to this frame first.
    pub seek: Option<u64>,
}

impl Order {
    /// This order, after one that nobody has seen yet.
    pub fn after(mut self, earlier: Self) -> Self {
        if self.song.is_none() {
            self.song = earlier.song;
            self.seek = self.seek.or(earlier.seek);
        }
        self
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// Also when there is nothing to play yet.
    Paused,
    Playing,
    /// Paused, because the song is over.
    Ended,
    Failed(Trouble),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    NotSound,
    Unsupported,
    Damaged,
    NotRead,
    NoSound,
    Busy,
}

/// What the thread says, in frames.
#[derive(Clone, Copy, Debug)]
pub struct State {
    pub order: u32,
    pub phase: Phase,
    pub position: u64,
    pub length: u64,
}

/// The thread that plays, or a test's.
pub trait Deck {
    fn order(&mut self, order: Order);
    /// The latest, if there is something new.
    fn state(&mut self) -> Option<State>;
}

#[derive(Clone)]
pub enum Msg {
    Open,
    Picked(Result<PickedFile, PickError>),
    /// The button.
    Toggle,
    /// This many frames ahead, or back.
    Skip(i64),
    Bar(CanvasPointer),
    Look,
}

pub struct Player<D> {
    deck: D,
    number: u32,
    song: Option<String>,
    /// Without a song: why there is none.
    trouble: Option<MsgId>,
    state: State,
    /// Where on the bar the pointer has it.
    held: Option<u64>,
}

impl<D: Deck> Player<D> {
    pub fn new(deck: D) -> Self {
        Self {
            deck,
            number: 0,
            song: None,
            trouble: None,
            state: State {
                order: 0,
                phase: Phase::Paused,
                position: 0,
                length: 0,
            },
            held: None,
        }
    }

    /// The window shows at once what was asked for, and no answer to an earlier order is believed.
    fn order(&mut self, song: Option<PickedFile>, playing: bool, seek: Option<u64>) {
        self.number = self.number.wrapping_add(1);
        self.state.phase = if playing {
            Phase::Playing
        } else {
            Phase::Paused
        };
        self.state.position = seek.unwrap_or(self.state.position);
        self.deck.order(Order {
            number: self.number,
            song,
            playing,
            seek,
        });
    }

    fn playing(&self) -> bool {
        self.state.phase == Phase::Playing
    }

    fn can_play(&self) -> bool {
        let song = !matches!(
            self.state.phase,
            Phase::Failed(
                Trouble::NotSound | Trouble::Unsupported | Trouble::Damaged | Trouble::NotRead
            )
        );
        self.song.is_some() && song
    }

    fn go_to(&mut self, frame: u64) {
        let playing = self.playing();
        self.order(None, playing, Some(frame.min(self.state.length)));
    }

    /// A press on the bar takes hold of the place, and letting go goes there.
    fn bar(&mut self, event: &CanvasPointer) {
        let part = f64::from((event.x / BAR.0).clamp(0.0, 1.0));
        let place = (part * self.state.length as f64) as u64;
        match event.event {
            Pointer::Press(Button::Primary) if self.can_play() => self.held = Some(place),
            Pointer::Motion if self.held.is_some() => self.held = Some(place),
            Pointer::Release(Button::Primary) if self.held.take().is_some() => self.go_to(place),
            Pointer::Cancel => self.held = None,
            _ => {}
        }
    }

    fn message(&self) -> Option<Text> {
        let name = || self.song.clone().unwrap_or_default();
        if let Some(why) = self.trouble {
            return Some(Text::id(why));
        }
        let Phase::Failed(why) = self.state.phase else {
            return None;
        };
        let id = match why {
            Trouble::NotSound => ids::NOT_SOUND,
            Trouble::Unsupported => ids::UNSUPPORTED,
            Trouble::Damaged => ids::DAMAGED,
            Trouble::NotRead => ids::NOT_READ,
            Trouble::NoSound => return Some(Text::id(ids::NO_SOUND)),
            Trouble::Busy => return Some(Text::id(ids::BUSY)),
        };
        Some(Text::id(id).with("name", name()))
    }
}

/// Frames as minutes and seconds, or hours too.
pub fn time(frames: u64) -> String {
    let seconds = frames / RATE;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

impl<D: Deck> App for Player<D> {
    type Message = Msg;

    fn title(&self) -> Text {
        match &self.song {
            Some(name) => Text::data(name.clone()), // i18n: data (file name)
            None => Text::id(ids::MUSIC_TITLE),
        }
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(520, 260).min(320, 220)
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let control = event.modifiers.contains(Modifiers::CONTROL);
        match event.key {
            Key::Character('o' | 'O') if control => Some(Msg::Open),
            Key::Character(' ') => Some(Msg::Toggle),
            Key::Named(Named::ArrowLeft) => Some(Msg::Skip(-(STEP as i64))),
            Key::Named(Named::ArrowRight) => Some(Msg::Skip(STEP as i64)),
            Key::Named(Named::Home) => Some(Msg::Skip(i64::MIN)),
            _ => None,
        }
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Open => {
                return Task::OpenFile(
                    OpenFile::new().filter(Text::id(ids::MUSIC_TITLE), &["wav", "mp3"]),
                );
            }
            Msg::Picked(Ok(file)) => {
                self.song = Some(file.name().to_string());
                self.trouble = None;
                self.held = None;
                self.state.length = 0;
                self.order(Some(file), true, Some(0));
                return Task::Focus("play");
            }
            // The user closed the dialog: what was there stays.
            Msg::Picked(Err(PickError::Cancelled)) => {}
            Msg::Picked(Err(why)) => {
                self.trouble = Some(match why {
                    PickError::Failed | PickError::NotAllowed => ids::NOT_OPENED,
                    _ => ids::NO_DIALOG,
                });
            }
            Msg::Toggle if self.can_play() => {
                self.trouble = None;
                let again = (self.state.phase == Phase::Ended).then_some(0);
                self.order(None, !self.playing(), again);
            }
            Msg::Skip(by) if self.can_play() => {
                self.go_to(self.state.position.saturating_add_signed(by));
            }
            Msg::Toggle | Msg::Skip(_) => {}
            Msg::Bar(event) => self.bar(&event),
            Msg::Look => {
                if let Some(state) = self.deck.state().filter(|s| s.order == self.number) {
                    self.state = state;
                }
            }
        }
        Task::None
    }

    fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
        Some(Msg::Picked(result))
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        // A paused song stands still, once the last order has been answered.
        if self.playing() || self.state.order != self.number {
            vec![every("look", LOOK, Msg::Look)]
        } else {
            Vec::new()
        }
    }

    fn header(&self) -> Option<Header<'_, Msg>> {
        let open = button(Text::id(ids::OPEN))
            .id("open")
            .length(Length::Fixed(100))
            .on_press(Msg::Open);
        Some(Header::new().start(vec![open]))
    }

    fn view(&self) -> Element<'_, Msg> {
        let mut parts = Vec::new();
        match (self.message(), &self.song) {
            (Some(message), _) => parts.push(label(message).status().fill()),
            (None, Some(name)) => {
                let name = label(Text::data(name.clone())); // i18n: data (file name)
                parts.push(name.size(TextSize::Title).truncate().fill());
            }
            (None, None) => {
                let hint = label(Text::id(ids::NOTHING_OPEN));
                parts.push(hint.color(Role::TextDim).fill());
            }
        }
        if self.can_play() {
            let length = self.state.length;
            let position = self.held.unwrap_or(self.state.position).min(length);
            let (now, all) = (time(position), time(length));
            let part = (position as f64 / length.max(1) as f64) as f32;
            let bar = canvas(BAR.0, BAR.1)
                .fit(Fit::Stretch)
                .name(
                    Text::id(ids::POSITION)
                        .with("now", now.clone())
                        .with("all", all.clone()),
                )
                .fill_rect(0.0, 9.0, BAR.0, 6.0, Role::SurfaceRaised)
                .fill_rect(0.0, 9.0, BAR.0 * part, 6.0, Role::Accent)
                .fill_rect((BAR.0 - 8.0) * part, 2.0, 8.0, 20.0, Role::TextBright)
                .on_pointer(|event| Some(Msg::Bar(event)));
            let bar: Element<'_, Msg> = bar.into();
            parts.push(bar.length(Length::Fixed(BAR.1 as u32)));
            let toggle = button(Text::id(if self.playing() {
                ids::PAUSE
            } else {
                ids::PLAY
            }));
            let toggle = toggle.id("play").on_press(Msg::Toggle);
            let times = row(vec![
                label(Text::data(now)).align(Align::Start), // i18n: data (time)
                toggle.length(Length::Fixed(BUTTON_WIDTH)),
                label(Text::data(all)).align(Align::End), // i18n: data (time)
            ]);
            parts.push(times.length(Length::Fixed(36)));
        }
        column(parts).spacing(12).padding(20)
    }
}

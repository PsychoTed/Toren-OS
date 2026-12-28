// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app: the logs as they were when it read them, and which part of them is shown.

use crate::entries::{Entry, Logs, Origin, Totals, What};
use crate::{ids, view};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{App, Element, Header, Task, Text, Timer, WindowSpec, every};

/// How often the app asks whether there is anything new.
pub const PERIOD: Duration = Duration::from_secs(2);
/// The list's [`Element::id`].
pub const LIST: &str = "entries";

/// The kernel, or a test's.
pub trait Source {
    /// The answer of a `sys_info` kind from line `from` on, and whether it was cut. `None` without the right to ask.
    fn read(&mut self, kind: u64, from: u64) -> Option<(&[u8], bool)>;
    /// When the computer started, in nanoseconds since 1970. `None` while the clock is not set.
    fn started(&self) -> Option<u64>;
}

/// `None` is everyone.
pub type From = Option<Origin>;

pub const FROM: [From; 5] = [
    None,
    Some(Origin::Service),
    Some(Origin::Program),
    Some(Origin::Kernel),
    Some(Origin::Hardware),
];

#[derive(Clone, Debug)]
pub enum Msg {
    /// Look for something new, without showing it.
    Look,
    /// Show what is new.
    Read,
    Problems(bool),
    From(From),
    Turn,
    Select(usize),
}

pub struct Viewer<S> {
    source: S,
    /// `None` when they cannot be read.
    pub logs: Option<Logs>,
    /// When the computer started, in nanoseconds since 1970.
    pub started_ns: Option<u64>,
    /// What has come since `logs` was read. It is not shown by itself, since the rows would move under the eyes and
    /// the pointer of who reads them.
    new: Totals,
    /// Only what went wrong.
    pub problems: bool,
    pub from: From,
    pub newest_first: bool,
    /// The entries in the list, in its order.
    pub shown: Vec<usize>,
    pub selected: Option<usize>,
}

impl<S: Source> Viewer<S> {
    pub fn new(source: S) -> Self {
        let mut viewer = Self {
            source,
            logs: None,
            started_ns: None,
            new: Totals::default(),
            problems: false,
            from: None,
            newest_first: true,
            shown: Vec::new(),
            selected: None,
        };
        viewer.read();
        viewer
    }

    fn read(&mut self) {
        self.logs = Logs::read(&mut self.source);
        self.started_ns = self.source.started();
        self.new = Totals::default();
        self.choose();
    }

    fn look(&mut self) {
        if let Some(logs) = &self.logs
            && let Some(now) = Totals::read(&mut self.source)
        {
            self.new = now.since(&logs.totals);
        }
    }

    /// How much is new in the logs that the chosen entries come from.
    pub fn news(&self) -> u64 {
        match (self.problems, self.from) {
            (true, _) => self.new.events,
            (_, Some(Origin::Hardware)) => self.new.hardware,
            (_, Some(_)) => self.new.events + self.new.system,
            _ => self.new.events + self.new.system + self.new.hardware,
        }
    }

    /// Whether `entry` is shown when `from` is chosen.
    fn wanted(&self, entry: &Entry, from: From) -> bool {
        let system = matches!(from, Some(Origin::Kernel | Origin::Service));
        // The kernel and the services write to the same log, so lines are gone for both.
        let gone = matches!(entry.what, What::Gone(_)) && system && entry.origin == Origin::Kernel;
        (!self.problems || entry.problem())
            && (from.is_none_or(|from| from == entry.origin) || gone)
    }

    /// How many entries there are when `from` is chosen.
    pub fn count(&self, from: From) -> usize {
        let entries = self.logs.iter().flat_map(|logs| &logs.entries);
        entries.filter(|entry| self.wanted(entry, from)).count()
    }

    fn choose(&mut self) {
        let entries = self.logs.iter().flat_map(|logs| &logs.entries).enumerate();
        let wanted = entries.filter(|(_, entry)| self.wanted(entry, self.from));
        let mut shown: Vec<usize> = wanted.map(|(index, _)| index).collect();
        if self.newest_first {
            shown.reverse();
        }
        self.shown = shown;
        self.selected = None;
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.logs.as_ref()?.entries.get(*self.shown.get(row)?)
    }
}

impl<S: Source> App for Viewer<S> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::EVENT_VIEWER_TITLE)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(960, 600).min(760, 420)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Look => {
                self.look();
                return Task::None;
            }
            Msg::Select(row) => {
                self.selected = Some(row);
                return Task::None;
            }
            Msg::Read => {
                self.read();
                return Task::ScrollTo(LIST, 0);
            }
            Msg::Problems(only) => self.problems = only,
            Msg::From(from) => self.from = from,
            Msg::Turn => self.newest_first = !self.newest_first,
        }
        self.choose();
        Task::ScrollTo(LIST, 0)
    }

    fn header(&self) -> Option<Header<'_, Msg>> {
        Some(view::header(self))
    }

    fn view(&self) -> Element<'_, Msg> {
        view::view(self)
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        vec![every("look", PERIOD, Msg::Look)]
    }
}

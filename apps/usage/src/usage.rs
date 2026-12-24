// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app: a reading every second, and the last minute of them.

use crate::ids;
use crate::sample::{Kind, Meter, Program, Reading};
use crate::view;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::time::Duration;
use toren_gui::app::{App, Element, Task, Text, Timer, WindowSpec, every};

const PERIOD: Duration = Duration::from_secs(1);
/// Points in a graph: a minute.
pub const POINTS: usize = 61;

/// Seconds that the table looks back when it sorts by processor use. With the last second alone, programs that do
/// about as little as each other would change places all the time, also under the pointer of who wants to click one.
const CALM: usize = 5;

/// What the kernel answers (`sys_info` kinds 1 and 4), and when.
pub struct Answers<'a> {
    pub ns: u64,
    pub memory: &'a [u8],
    pub processes: &'a [u8],
    /// There was more than fits in one answer.
    pub cut: bool,
}

/// The kernel, or a test's.
pub trait Source {
    /// `None` without the right to ask.
    fn read(&mut self) -> Option<Answers<'_>>;
}

/// The newest value is the last.
#[derive(Default)]
pub struct History(pub VecDeque<u64>);

impl History {
    fn add(&mut self, value: u64) {
        if self.0.len() == POINTS {
            self.0.pop_front();
        }
        self.0.push_back(value);
    }
}

/// Which program a row is about, however the rows are sorted.
type Key = (Kind, String, Option<u64>);

fn key(program: &Program) -> Key {
    (program.kind, program.name.clone(), program.number)
}

fn is((kind, name, number): &Key, program: &Program) -> bool {
    program.kind == *kind && program.name == *name && program.number == *number
}

/// The last minute of one program, for its line in the graphs.
struct Past {
    key: Key,
    cpu: History,
    memory: History,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Kind,
    Cpu,
    Memory,
    Threads,
    Copies,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Read,
    Sort(Column),
    Select(usize),
}

pub struct Usage<S> {
    source: S,
    meter: Meter,
    /// `None` when the numbers cannot be read. Its programs are in the order of the table.
    pub now: Option<Reading>,
    pub cut: bool,
    pub cpu: History,
    pub memory: History,
    pub threads: History,
    pub cores: Vec<History>,
    past: Vec<Past>,
    pub order: Column,
    pub descending: bool,
    selected: Option<Key>,
}

impl<S: Source> Usage<S> {
    pub fn new(source: S) -> Self {
        let mut usage = Self {
            source,
            meter: Meter::default(),
            now: None,
            cut: false,
            cpu: History::default(),
            memory: History::default(),
            threads: History::default(),
            cores: Vec::new(),
            past: Vec::new(),
            order: Column::Cpu,
            descending: true,
            selected: None,
        };
        usage.read();
        usage
    }

    fn read(&mut self) {
        let first = self.now.is_none();
        let Some(answers) = self.source.read() else {
            self.now = None;
            return;
        };
        self.cut = answers.cut;
        let reading = self
            .meter
            .read(answers.ns, answers.memory, answers.processes);
        // The first one does not know what the processor does.
        if !first {
            self.remember(&reading);
        }
        self.now = Some(reading);
        self.sort();
    }

    fn remember(&mut self, reading: &Reading) {
        self.cpu.add(reading.cpu);
        self.memory.add(reading.of_memory(reading.used));
        self.threads.add(reading.threads);
        self.cores
            .resize_with(reading.cores.len(), History::default);
        for (core, share) in self.cores.iter_mut().zip(&reading.cores) {
            core.add(*share);
        }
        // A program that has ended is forgotten, one that is new starts with an empty line.
        self.past
            .retain(|past| reading.programs.iter().any(|p| is(&past.key, p)));
        for program in &reading.programs {
            let key = key(program);
            let at = self.past.iter().position(|past| past.key == key);
            let at = at.unwrap_or_else(|| {
                self.past.push(Past {
                    key,
                    cpu: History::default(),
                    memory: History::default(),
                });
                self.past.len() - 1
            });
            self.past[at].cpu.add(program.cpu);
            self.past[at].memory.add(reading.of_memory(program.memory));
        }
    }

    fn sort(&mut self) {
        let (order, descending) = (self.order, self.descending);
        let past = &self.past;
        let lately = |program: &Program| -> u64 {
            let same = |past: &&Past| is(&past.key, program);
            let cpu = past
                .iter()
                .find(same)
                .map(|past| past.cpu.0.iter().rev().take(CALM));
            cpu.into_iter().flatten().sum()
        };
        let Some(reading) = &mut self.now else {
            return;
        };
        reading.programs.sort_by(|a, b| {
            let number = |p: &Program| match order {
                Column::Name | Column::Kind => 0,
                Column::Cpu => lately(p),
                Column::Memory => p.memory,
                Column::Threads => p.threads,
                Column::Copies => p.copies,
            };
            let found = match order {
                Column::Name => a.name.cmp(&b.name),
                Column::Kind => a.kind.cmp(&b.kind),
                _ => number(a).cmp(&number(b)),
            };
            let found = if descending { found.reverse() } else { found };
            // Those that are alike keep their places from one second to the next.
            found
                .then_with(|| Reverse(a.memory).cmp(&Reverse(b.memory)))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.number.cmp(&b.number))
        });
    }

    /// The selected program's row.
    pub fn selected(&self) -> Option<usize> {
        let key = self.selected.as_ref()?;
        let programs = &self.now.as_ref()?.programs;
        programs.iter().position(|p| is(key, p))
    }

    /// The selected program with its lines for the processor and the memory.
    pub fn chosen(&self) -> Option<(&Program, Option<(&History, &History)>)> {
        let program = &self.now.as_ref()?.programs[self.selected()?];
        let past = self
            .past
            .iter()
            .find(|past| Some(&past.key) == self.selected.as_ref());
        Some((program, past.map(|past| (&past.cpu, &past.memory))))
    }
}

impl<S: Source> App for Usage<S> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::USAGE_TITLE)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(860, 600).min(640, 500)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Read => self.read(),
            Msg::Sort(column) => {
                // Names from A, numbers from the largest.
                self.descending = match self.order == column {
                    true => !self.descending,
                    false => !matches!(column, Column::Name | Column::Kind),
                };
                self.order = column;
                self.sort();
            }
            Msg::Select(row) => {
                let programs = self.now.iter().flat_map(|now| &now.programs);
                let wanted = programs.map(key).nth(row);
                self.selected = wanted;
            }
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        view::view(self)
    }

    /// Also while the window is minimized, so that the graphs have no gaps.
    fn timers(&self) -> Vec<Timer<Msg>> {
        vec![every("read", PERIOD, Msg::Read)]
    }
}

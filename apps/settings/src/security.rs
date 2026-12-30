// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Security: how much protection the user trades for speed (ADR-0028 section 8). Three levels, each
//! choice on its own, what is always on, and what Toren does not protect against. A choice shows only where it makes a
//! difference on this computer, and the level is always worked out from the choices.

use crate::appearance::{Msg as PageMsg, Status, Worker, heading, line};
use crate::ids;
use crate::protections::{Protections, Wishes};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Length, MsgId, Role, Text, button, checkbox, column, divider, label, row,
};
use toren_settings::logs::{Answer, Request};
use toren_settings::{Barrier, NetworkCards, Threads};

/// Bits of `sys_info`'s security record (docs/ABI.md).
pub const MELTDOWN: u32 = 1 << 10;
pub const BOTH_THREADS_WORK: u32 = 1 << 12;
pub const ONE_THREAD_WORKS: u32 = 1 << 13;
pub const THREADS_KNOWN: u32 = 1 << 14;
pub const THREADS_LEAK: u32 = 1 << 15;
pub const HAS_BARRIER: u32 = 1 << 17;
/// What holds now, if two threads of a core work: never two programs on one core, or only those that locked themselves in.
pub const KEPT_APART: u32 = 1 << 16;
pub const GUARDED: u32 = 1 << 20;
pub const BARRIER_USED: u32 = 1 << 18;
/// This kernel can keep two programs off the same core, whether or not it does so now.
pub const CAN_KEEP_APART: u32 = 1 << 19;

/// Whether the kernel, which says `facts`, already does what is `saved` about the threads and the barrier.
pub fn holds(saved: Protections, facts: u32) -> bool {
    let has = |bits| facts & bits != 0;
    let now = if has(ONE_THREAD_WORKS) {
        Threads::One
    } else if has(KEPT_APART) {
        Threads::Apart
    } else if has(GUARDED) {
        Threads::Guard
    } else {
        Threads::Shared
    };
    let threads = !has(BOTH_THREADS_WORK | ONE_THREAD_WORKS) || now == saved.threads;
    let barrier = !has(HAS_BARRIER) || has(BARRIER_USED) == (saved.barrier == Barrier::On);
    threads && barrier
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Locked,
    Recommended,
    Fast,
}

/// The page is taller than its window, so it has parts that a line leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Levels,
    Own,
    Always,
    Missing,
}

#[derive(Clone, Copy, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    Go(Part),
    Level(Level),
    Threads(Threads),
    Barrier(Barrier),
    Cards(NetworkCards),
    Undo,
    Save,
    Tick,
}

pub struct Security<W> {
    pub wishes: Wishes<W>,
    part: Part,
    /// What the user chose here and has not saved.
    draft: Option<Protections>,
}

impl<W: Worker<Request, Option<Answer>>> Security<W> {
    pub fn new(wishes: Wishes<W>) -> Self {
        Self {
            wishes,
            part: Part::Levels,
            draft: None,
        }
    }

    pub fn update(&mut self, message: Msg) {
        let change = |draft: &mut Protections| match message {
            Msg::Threads(threads) => draft.threads = threads,
            Msg::Barrier(barrier) => draft.barrier = barrier,
            Msg::Cards(cards) => draft.cards = cards,
            _ => {}
        };
        match message {
            Msg::Open => {
                self.part = Part::Levels;
                self.draft = None;
                self.wishes.open();
                self.wishes.look();
            }
            Msg::Go(part) => self.part = part,
            Msg::Undo => self.draft = None,
            Msg::Level(level) => {
                self.draft = self.shown().map(|shown| self.at_level(shown, level));
            }
            Msg::Threads(_) | Msg::Barrier(_) | Msg::Cards(_) => {
                self.draft = self.shown().map(|mut shown| {
                    change(&mut shown);
                    shown
                });
            }
            Msg::Save => {
                if let Some(draft) = self.changed() {
                    self.wishes.ask(draft);
                }
            }
            Msg::Tick => self.wishes.tick(),
        }
        // Choosing again takes the old answer away.
        if self.changed().is_some() && !matches!(message, Msg::Save | Msg::Tick) && !self.waits() {
            self.wishes.status = Status::None;
        }
    }

    pub fn poll(&mut self) {
        self.wishes.poll();
    }

    pub fn waits(&self) -> bool {
        self.wishes.waits()
    }

    fn saved(&self) -> Option<Protections> {
        self.wishes.saved.filter(|saved| saved.known())
    }

    fn shown(&self) -> Option<Protections> {
        let saved = self.saved()?;
        Some(self.draft.unwrap_or(saved))
    }

    fn changed(&self) -> Option<Protections> {
        self.draft.filter(|draft| Some(*draft) != self.saved())
    }

    fn fact(&self, bits: u32) -> bool {
        self.wishes.facts.unwrap_or(0) & bits != 0
    }

    /// Two threads of a core exist, and this kernel can do all that the page offers for them.
    fn has_threads(&self) -> bool {
        self.fact(CAN_KEEP_APART)
            && self.fact(THREADS_KNOWN)
            && self.fact(BOTH_THREADS_WORK | ONE_THREAD_WORKS)
    }

    /// The choices that make no difference here stay as they are.
    fn at_level(&self, mut p: Protections, level: Level) -> Protections {
        if self.has_threads() {
            p.threads = match level {
                Level::Locked => Threads::One,
                Level::Recommended => Threads::Guard,
                Level::Fast => Threads::Shared,
            };
        }
        if self.fact(HAS_BARRIER) {
            p.barrier = match level {
                Level::Locked | Level::Recommended => Barrier::On,
                Level::Fast => Barrier::Off,
            };
        }
        p.cards = match level {
            Level::Locked => NetworkCards::Shielded,
            Level::Recommended | Level::Fast => NetworkCards::All,
        };
        p
    }

    /// The levels there are: without a choice that costs speed, none is faster than the recommended one.
    fn levels(&self) -> Vec<Level> {
        let mut levels = vec![Level::Locked, Level::Recommended];
        if self.has_threads() || self.fact(HAS_BARRIER) {
            levels.push(Level::Fast);
        }
        levels
    }

    /// `None`: choices of the user's own.
    fn level(&self, p: Protections) -> Option<Level> {
        let same =
            |a: Protections| (a.threads, a.barrier, a.cards) == (p.threads, p.barrier, p.cards);
        // The recommended one first: on some processors two are the same.
        let mut levels = self.levels();
        levels.sort_by_key(|level| *level != Level::Recommended);
        levels
            .into_iter()
            .find(|level| same(self.at_level(p, *level)))
    }

    /// What an unsaved choice means, until there is something to tell about a saved one.
    pub fn status(&self) -> &Status {
        static WEAKER: Status = Status::Warning(ids::SECURITY_WEAKER);
        static STRONGER: Status = Status::Good(ids::SECURITY_STRONGER, String::new());
        match (&self.wishes.status, self.changed(), self.saved()) {
            (Status::None, Some(draft), Some(saved)) if saved.lowered_in(draft) => &WEAKER,
            (Status::None, Some(_), Some(_)) => &STRONGER,
            (status, ..) => status,
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let mut page = match self.part {
            Part::Levels => self.first(),
            Part::Own => self.own(),
            Part::Always => self.always(),
            Part::Missing => self.missing(),
        };
        if matches!(self.part, Part::Levels | Part::Own) && self.changed().is_some() {
            page.push(
                row(vec![
                    press(ids::SECURITY_UNDO, Msg::Undo),
                    press(ids::SECURITY_SAVE, Msg::Save).id("save"),
                ])
                .spacing(8),
            );
        }
        page
    }

    fn first(&self) -> Vec<Element<'_, PageMsg>> {
        let shown = self.shown();
        let level = shown.and_then(|shown| self.level(shown));
        let levels = self.levels().into_iter().map(|this| {
            let name = match this {
                Level::Locked => ids::LEVEL_LOCKED,
                Level::Recommended => ids::LEVEL_RECOMMENDED,
                Level::Fast => ids::LEVEL_FAST,
            };
            let element = button(Text::id(name)).selected(shown.is_some() && level == Some(this));
            if shown.is_some() {
                element.on_press(PageMsg::Security(Msg::Level(this)))
            } else {
                element
            }
        });
        let about = match level {
            _ if self.wishes.saved.is_none() => ids::ERROR_SETTINGS,
            _ if shown.is_none() => ids::SECURITY_NOT_INSTALLED,
            None => ids::LEVEL_OWN_HINT,
            Some(Level::Locked) if self.levels().contains(&Level::Fast) => ids::LEVEL_LOCKED_HINT,
            Some(Level::Locked) => ids::LEVEL_LOCKED_CARDS,
            Some(Level::Recommended) => ids::LEVEL_RECOMMENDED_HINT,
            Some(Level::Fast) => ids::LEVEL_FAST_HINT,
        };
        let part = |name, more, part| line(name, more, PageMsg::Security(Msg::Go(part)));
        vec![
            text(ids::SECURITY_HINT, 2).color(Role::TextDim),
            row(levels.collect()).spacing(8),
            text(about, 4),
            column(vec![
                part(ids::SECURITY_OWN, ids::SECURITY_OWN_HINT, Part::Own),
                divider(),
                part(
                    ids::SECURITY_ALWAYS,
                    ids::SECURITY_ALWAYS_HINT,
                    Part::Always,
                ),
                divider(),
                part(
                    ids::SECURITY_MISSING,
                    ids::SECURITY_MISSING_HINT,
                    Part::Missing,
                ),
            ])
            .length(Length::Shrink)
            .panel(),
        ]
    }

    fn own(&self) -> Vec<Element<'_, PageMsg>> {
        let mut page = vec![back()];
        let Some(shown) = self.shown() else {
            page.push(text(ids::SECURITY_NOT_INSTALLED, 4));
            return page;
        };
        if self.has_threads() {
            let now = shown.threads;
            let modes = [
                (ids::THREADS_ONE, Threads::One),
                (ids::THREADS_APART, Threads::Apart),
                (ids::THREADS_GUARD, Threads::Guard),
                (ids::THREADS_SHARED, Threads::Shared),
            ]
            .map(|(name, mode)| press(name, Msg::Threads(mode)).selected(now == mode));
            let about = match now {
                Threads::One => ids::THREADS_ONE_HINT,
                Threads::Shared => ids::THREADS_SHARED_HINT,
                Threads::Apart if self.fact(THREADS_LEAK) => ids::THREADS_APART_LEAKS,
                Threads::Apart => ids::THREADS_APART_HINT,
                _ if self.fact(THREADS_LEAK) => ids::THREADS_GUARD_LEAKS,
                _ => ids::THREADS_GUARD_HINT,
            };
            page.extend([
                heading(ids::THREADS),
                row(modes.into()).spacing(8),
                text(about, 3).color(Role::TextDim),
            ]);
        }
        if self.fact(HAS_BARRIER) {
            let on = shown.barrier == Barrier::On;
            let other = if on { Barrier::Off } else { Barrier::On };
            page.extend([
                checkbox(Text::id(ids::BARRIER), on)
                    .on_press(PageMsg::Security(Msg::Barrier(other)))
                    .id("barrier"),
                text(ids::BARRIER_HINT, 3).color(Role::TextDim),
            ]);
        }
        let all = shown.cards == NetworkCards::All;
        let other = if all {
            NetworkCards::Shielded
        } else {
            NetworkCards::All
        };
        page.extend([
            checkbox(Text::id(ids::NETWORK_CARDS), all)
                .on_press(PageMsg::Security(Msg::Cards(other)))
                .id("cards"),
            text(ids::CARDS_HINT, 3).color(Role::TextDim),
        ]);
        page
    }

    fn always(&self) -> Vec<Element<'_, PageMsg>> {
        let mut items = vec![
            (ids::ALWAYS_APART, ids::ALWAYS_APART_HINT),
            (ids::ALWAYS_CODE, ids::ALWAYS_CODE_HINT),
            (ids::ALWAYS_UPDATES, ids::ALWAYS_UPDATES_HINT),
        ];
        // Where the processor does not have the flaw there is nothing to turn on.
        if self.fact(MELTDOWN) {
            items.push((ids::ALWAYS_MELTDOWN, ids::ALWAYS_MELTDOWN_HINT));
        }
        facts(items)
    }

    fn missing(&self) -> Vec<Element<'_, PageMsg>> {
        let mut items = vec![
            (ids::MISSING_LOCK, ids::MISSING_LOCK_HINT),
            (ids::MISSING_START, ids::MISSING_START_HINT),
            (ids::MISSING_GUESSES, ids::MISSING_GUESSES_HINT),
        ];
        // Only these two keep every program from finding out what another does.
        let apart = matches!(
            self.saved().map(|saved| saved.threads),
            Some(Threads::One | Threads::Apart)
        );
        let shared = self.fact(BOTH_THREADS_WORK) && !(apart && self.fact(CAN_KEEP_APART));
        if shared || !self.fact(THREADS_KNOWN) {
            items.push((ids::MISSING_THREADS, ids::MISSING_THREADS_HINT));
        }
        facts(items)
    }
}

fn facts<'a>(items: Vec<(MsgId, MsgId)>) -> Vec<Element<'a, PageMsg>> {
    let mut page = vec![back()];
    for (name, more) in items {
        page.extend([heading(name), text(more, 3).color(Role::TextDim)]);
    }
    page
}

fn back<'a>() -> Element<'a, PageMsg> {
    row(vec![
        press(ids::SECURITY_BACK, Msg::Go(Part::Levels)).id("back"),
        label(Text::data("")).fill(), // i18n: data (empty)
    ])
}

fn press<'a>(name: MsgId, message: Msg) -> Element<'a, PageMsg> {
    button(Text::id(name)).on_press(PageMsg::Security(message))
}

fn text<'a>(id: MsgId, lines: u32) -> Element<'a, PageMsg> {
    label(Text::id(id))
        .align(Align::Start)
        .length(Length::Fixed(22 * lines))
}

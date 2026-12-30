// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Security: how much protection the user trades for speed (ADR-0028 section 8). Three levels, each
//! protection on its own, what is always on, and what Toren does not protect against. Each protection says if this
//! processor needs it and what the kernel does. It can be chosen only where that makes a difference on this computer,
//! and the level is always worked out from the choices.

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
use toren_settings::{Barrier, Branches, NetworkCards, Threads};

/// Bits of `sys_info`'s security record (docs/ABI.md).
pub const MELTDOWN: u32 = 1 << 10;
pub const HIDDEN: u32 = 1 << 11;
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

/// The two bits from here: what keeps the kernel from following the guesses that programs teach the processor.
pub const BRANCHES: u32 = 21;
pub const NOTHING: u32 = 1;
pub const EACH_ENTRY: u32 = 2;
pub const ITSELF: u32 = 3;
/// With `EACH_ENTRY`, the two bits from here: against whom, numbered as [`Branches`].
pub const BRANCHES_WHO: u32 = 23;
/// The two bits from here: whether programs can find what others left in the processor's buffers.
pub const BUFFERS: u32 = 25;
pub const NO_TRACES: u32 = 1;
pub const CLEARED: u32 = 2;
pub const LEFT: u32 = 3;

/// The two bits from here: which network cards are used now.
pub const CARDS: u32 = 27;
pub const ALL_CARDS: u32 = 1;
pub const ONLY_SHIELDED: u32 = 2;
pub const STARTING: u32 = 3;
/// The other choice of network cards restarts the network.
pub const CARDS_RESTART: u32 = 1 << 29;

/// The number in the two bits from `at`.
fn pair(facts: u32, at: u32) -> u32 {
    facts >> at & 3
}

/// What the kernel, which says `facts`, does about threads. `None`: a core has one thread, or the kernel does not say.
fn threads_now(facts: u32) -> Option<Threads> {
    let has = |bits| facts & bits != 0;
    has(BOTH_THREADS_WORK | ONE_THREAD_WORKS).then(|| {
        if has(ONE_THREAD_WORKS) {
            Threads::One
        } else if has(KEPT_APART) {
            Threads::Apart
        } else if has(GUARDED) {
            Threads::Guard
        } else {
            Threads::Shared
        }
    })
}

fn barrier_now(facts: u32) -> Option<Barrier> {
    (facts & HAS_BARRIER != 0).then_some(if facts & BARRIER_USED != 0 {
        Barrier::On
    } else {
        Barrier::Off
    })
}

fn branches_now(facts: u32) -> Option<Branches> {
    if pair(facts, BRANCHES) != EACH_ENTRY {
        return None;
    }
    match pair(facts, BRANCHES_WHO) {
        1 => Some(Branches::All),
        2 => Some(Branches::Guard),
        3 => Some(Branches::Off),
        _ => None,
    }
}

/// `None`: no network card depends on the choice here, or the network is just starting.
fn cards_now(facts: u32) -> Option<NetworkCards> {
    match pair(facts, CARDS) {
        ALL_CARDS => Some(NetworkCards::All),
        ONLY_SHIELDED => Some(NetworkCards::Shielded),
        _ => None,
    }
}

/// Whether the kernel, which says `facts`, already does what is `saved`. `None`: all but the network, which is starting.
pub fn holds(saved: Protections, facts: u32) -> Option<bool> {
    let holds = threads_now(facts).is_none_or(|now| now == saved.threads)
        && barrier_now(facts).is_none_or(|now| now == saved.barrier)
        && branches_now(facts).is_none_or(|now| now == saved.branches)
        && cards_now(facts).is_none_or(|now| now == saved.cards);
    (!holds || pair(facts, CARDS) != STARTING).then_some(holds)
}

/// One protection, with a page of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guard {
    Threads,
    Barrier,
    Branches,
    Meltdown,
    Buffers,
    Cards,
}

impl Guard {
    const ALL: [Self; 6] = [
        Self::Threads,
        Self::Barrier,
        Self::Branches,
        Self::Meltdown,
        Self::Buffers,
        Self::Cards,
    ];

    fn name(self) -> MsgId {
        match self {
            Self::Threads => ids::THREADS,
            Self::Barrier => ids::BARRIER,
            Self::Branches => ids::BRANCHES,
            Self::Meltdown => ids::MELTDOWN,
            Self::Buffers => ids::BUFFERS,
            Self::Cards => ids::CARDS,
        }
    }
}

const THREAD_MODES: [(MsgId, Threads); 4] = [
    (ids::THREADS_ONE, Threads::One),
    (ids::THREADS_APART, Threads::Apart),
    (ids::THREADS_GUARD, Threads::Guard),
    (ids::THREADS_SHARED, Threads::Shared),
];
const BRANCH_MODES: [(MsgId, Branches); 3] = [
    (ids::BRANCHES_ALL, Branches::All),
    (ids::BRANCHES_GUARD, Branches::Guard),
    (ids::STATE_OFF, Branches::Off),
];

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
    /// Every protection, and one of them.
    Guards,
    Guard(Guard),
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
    Branches(Branches),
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
            Msg::Branches(branches) => draft.branches = branches,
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
            Msg::Threads(_) | Msg::Barrier(_) | Msg::Branches(_) | Msg::Cards(_) => {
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

    /// The kernel shields itself at each entry, so it can also do so for fewer programs.
    fn has_branches(&self) -> bool {
        self.facts(BRANCHES) == EACH_ENTRY
    }

    fn facts(&self, at: u32) -> u32 {
        pair(self.wishes.facts.unwrap_or(0), at)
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
        if self.has_branches() {
            p.branches = match level {
                Level::Locked => Branches::All,
                Level::Recommended => Branches::Guard,
                Level::Fast => Branches::Off,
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
        if self.has_threads() || self.fact(HAS_BARRIER) || self.has_branches() {
            levels.push(Level::Fast);
        }
        levels
    }

    /// `None`: choices of the user's own.
    fn level(&self, p: Protections) -> Option<Level> {
        // The recommended one first: on some processors two are the same.
        let mut levels = self.levels();
        levels.sort_by_key(|level| *level != Level::Recommended);
        levels
            .into_iter()
            .find(|level| self.at_level(p, *level) == p)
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
            Part::Guards => self.guards(),
            Part::Guard(guard) => self.guard(guard),
            Part::Always => self.always(),
            Part::Missing => self.missing(),
        };
        if matches!(self.part, Part::Levels | Part::Guards | Part::Guard(_))
            && let Some(draft) = self.changed()
        {
            let cards = self.saved().is_some_and(|saved| saved.cards != draft.cards);
            if cards && self.fact(CARDS_RESTART) {
                page.push(text(ids::CARDS_RESTART, 2));
            }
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
            _ if shown.is_none() => self.unsaved(),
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
                part(
                    ids::SECURITY_GUARDS,
                    ids::SECURITY_GUARDS_HINT,
                    Part::Guards,
                ),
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

    /// Whether the user can choose here.
    fn choosable(&self, guard: Guard) -> bool {
        self.saved().is_some()
            && match guard {
                Guard::Threads => self.has_threads(),
                Guard::Barrier => self.fact(HAS_BARRIER),
                Guard::Branches => self.has_branches(),
                Guard::Meltdown | Guard::Buffers => false,
                Guard::Cards => true,
            }
    }

    /// The choice is saved, but the kernel does something else until it starts again.
    fn later(&self, guard: Guard) -> bool {
        let (Some(saved), Some(facts)) = (self.saved(), self.wishes.facts) else {
            return false;
        };
        let chosen = self.shown().unwrap_or(saved);
        match guard {
            _ if !self.choosable(guard) => false,
            Guard::Threads => {
                chosen.threads == saved.threads && threads_now(facts) != Some(saved.threads)
            }
            Guard::Barrier => {
                chosen.barrier == saved.barrier && barrier_now(facts) != Some(saved.barrier)
            }
            Guard::Branches => {
                chosen.branches == saved.branches && branches_now(facts) != Some(saved.branches)
            }
            Guard::Cards => {
                chosen.cards == saved.cards
                    && cards_now(facts).is_some_and(|now| now != saved.cards)
            }
            Guard::Meltdown | Guard::Buffers => false,
        }
    }

    /// What the user chose, or else what the kernel does, in a few words.
    fn state(&self, guard: Guard) -> MsgId {
        let facts = self.wishes.facts.unwrap_or(0);
        let shown = self.shown().filter(|_| self.choosable(guard));
        if self.later(guard) {
            return ids::STATE_LATER;
        }
        match guard {
            Guard::Threads => {
                let now = shown.map(|p| p.threads).or(threads_now(facts));
                let mode = THREAD_MODES
                    .into_iter()
                    .find(|(_, mode)| Some(*mode) == now);
                match mode {
                    Some((name, _)) => name,
                    None if self.fact(THREADS_KNOWN) => ids::STATE_ONE_THREAD,
                    None => ids::STATE_UNKNOWN,
                }
            }
            Guard::Barrier => match shown.map(|p| p.barrier).or(barrier_now(facts)) {
                Some(Barrier::On) => ids::STATE_ON,
                Some(_) => ids::STATE_OFF,
                None => ids::STATE_NOTHING,
            },
            Guard::Branches => match self.facts(BRANCHES) {
                NOTHING => ids::STATE_NOTHING,
                ITSELF => ids::STATE_ITSELF,
                EACH_ENTRY => {
                    let now = shown.map(|p| p.branches).or(branches_now(facts));
                    BRANCH_MODES
                        .into_iter()
                        .find(|(_, mode)| Some(*mode) == now)
                        .map_or(ids::STATE_UNKNOWN, |(name, _)| name)
                }
                _ => ids::STATE_UNKNOWN,
            },
            Guard::Meltdown => match (self.fact(MELTDOWN), self.fact(HIDDEN)) {
                _ if self.wishes.facts.is_none() => ids::STATE_UNKNOWN,
                (_, true) => ids::STATE_NEEDED,
                (true, false) => ids::STATE_LACKING,
                (false, false) => ids::STATE_UNNEEDED,
            },
            Guard::Buffers => match self.facts(BUFFERS) {
                NO_TRACES => ids::STATE_UNNEEDED,
                CLEARED => ids::STATE_NEEDED,
                LEFT => ids::STATE_LACKING,
                _ => ids::STATE_UNKNOWN,
            },
            Guard::Cards => match shown.map(|p| p.cards) {
                Some(NetworkCards::All) => ids::CARDS_ALL,
                Some(NetworkCards::Shielded) => ids::CARDS_SHIELDED,
                _ => ids::STATE_UNSAVED,
            },
        }
    }

    fn guards(&self) -> Vec<Element<'_, PageMsg>> {
        let mut lines = Vec::new();
        for guard in Guard::ALL {
            if !lines.is_empty() {
                lines.push(divider());
            }
            let go = PageMsg::Security(Msg::Go(Part::Guard(guard)));
            lines.push(line(guard.name(), self.state(guard), go));
        }
        vec![
            back(Part::Levels),
            column(lines).length(Length::Shrink).panel(),
        ]
    }

    fn guard(&self, guard: Guard) -> Vec<Element<'_, PageMsg>> {
        let mut page = vec![back(Part::Guards), heading(guard.name())];
        let shown = self.shown().filter(|_| self.choosable(guard));
        let about = |id| text(id, 4).color(Role::TextDim);
        let Some(shown) = shown else {
            page.push(text(self.state(guard), 1));
            page.push(about(match guard {
                Guard::Threads => ids::THREADS_ABOUT,
                Guard::Barrier => ids::BARRIER_HINT,
                Guard::Branches => match self.facts(BRANCHES) {
                    ITSELF => ids::BRANCHES_ITSELF_HINT,
                    _ => ids::BRANCHES_OFF_HINT,
                },
                Guard::Meltdown => ids::MELTDOWN_HINT,
                Guard::Buffers if self.facts(BUFFERS) == LEFT => ids::BUFFERS_LEFT_HINT,
                Guard::Buffers => ids::BUFFERS_HINT,
                Guard::Cards => ids::CARDS_HINT,
            }));
            // Here is nothing to choose from, but on an installed Toren there would be.
            let elsewhere = match guard {
                Guard::Threads => self.has_threads(),
                Guard::Barrier => self.fact(HAS_BARRIER),
                Guard::Branches => self.has_branches(),
                Guard::Meltdown | Guard::Buffers => false,
                Guard::Cards => true,
            };
            if elsewhere {
                page.push(text(self.unsaved(), 4));
            }
            return page;
        };
        match guard {
            Guard::Threads => {
                let now = shown.threads;
                let modes = THREAD_MODES
                    .map(|(name, mode)| press(name, Msg::Threads(mode)).selected(now == mode));
                let hint = match now {
                    Threads::One => ids::THREADS_ONE_HINT,
                    Threads::Shared => ids::THREADS_SHARED_HINT,
                    Threads::Apart if self.fact(THREADS_LEAK) => ids::THREADS_APART_LEAKS,
                    Threads::Apart => ids::THREADS_APART_HINT,
                    _ if self.fact(THREADS_LEAK) => ids::THREADS_GUARD_LEAKS,
                    _ => ids::THREADS_GUARD_HINT,
                };
                page.extend([row(modes.into()).spacing(8), about(hint)]);
            }
            Guard::Barrier => {
                let on = shown.barrier == Barrier::On;
                let other = if on { Barrier::Off } else { Barrier::On };
                page.extend([
                    checkbox(Text::id(ids::STATE_ON), on)
                        .on_press(PageMsg::Security(Msg::Barrier(other)))
                        .id("barrier"),
                    about(ids::BARRIER_HINT),
                ]);
            }
            Guard::Branches => {
                let now = shown.branches;
                let modes = BRANCH_MODES
                    .map(|(name, mode)| press(name, Msg::Branches(mode)).selected(now == mode));
                let hint = match now {
                    Branches::All => ids::BRANCHES_ALL_HINT,
                    Branches::Off => ids::BRANCHES_OFF_HINT,
                    // What a foreign program taught the processor is still there when one of Toren's own runs.
                    _ if shown.barrier != Barrier::On || !self.fact(HAS_BARRIER) => {
                        ids::BRANCHES_GUARD_ALL
                    }
                    _ => ids::BRANCHES_GUARD_HINT,
                };
                page.extend([row(modes.into()).spacing(8), about(hint)]);
            }
            Guard::Cards => {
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
                    about(ids::CARDS_HINT),
                ]);
            }
            // `choosable` is false for these.
            Guard::Meltdown | Guard::Buffers => {}
        }
        if self.later(guard) {
            page.push(text(ids::STATE_LATER, 1));
        }
        page
    }

    /// Why nothing can be saved.
    fn unsaved(&self) -> MsgId {
        if self.wishes.saved.is_none() {
            ids::ERROR_SETTINGS
        } else {
            ids::SECURITY_NOT_INSTALLED
        }
    }

    fn always(&self) -> Vec<Element<'_, PageMsg>> {
        facts(vec![
            (ids::ALWAYS_APART, ids::ALWAYS_APART_HINT),
            (ids::ALWAYS_CODE, ids::ALWAYS_CODE_HINT),
            (ids::ALWAYS_UPDATES, ids::ALWAYS_UPDATES_HINT),
        ])
    }

    fn missing(&self) -> Vec<Element<'_, PageMsg>> {
        let now = self.wishes.facts.unwrap_or(0);
        let open = branches_now(now) == Some(Branches::Off)
            || barrier_now(now) == Some(Barrier::Off)
            || pair(now, BRANCHES) == NOTHING
            || pair(now, BUFFERS) == LEFT
            || now & (MELTDOWN | HIDDEN) == MELTDOWN;
        let guesses = if open {
            ids::MISSING_GUESSES_OPEN
        } else {
            ids::MISSING_GUESSES_HINT
        };
        let mut items = vec![
            (ids::MISSING_LOCK, ids::MISSING_LOCK_HINT),
            (ids::MISSING_START, ids::MISSING_START_HINT),
            (ids::MISSING_GUESSES, guesses),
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
    let mut page = vec![back(Part::Levels)];
    for (name, more) in items {
        page.extend([heading(name), text(more, 3).color(Role::TextDim)]);
    }
    page
}

fn back<'a>(to: Part) -> Element<'a, PageMsg> {
    row(vec![
        press(ids::SECURITY_BACK, Msg::Go(to)).id("back"),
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

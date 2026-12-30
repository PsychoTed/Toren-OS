// SPDX-License-Identifier: MIT OR Apache-2.0
//! Wishes for other protections, for the pages Security and Network. The log worker passes them on, since this app may
//! not save anything. Less protection then waits until the user allows it behind Ctrl+Alt+Del (ADR-0028).

use crate::appearance::{Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use toren_settings::logs::{Answer, Protected, Request};
use toren_settings::{ASK_NS, Barrier, Branches, Change, NetworkCards, Threads, Value};

/// How often the settings are read again while a wish waits for the user.
pub const TICK: core::time::Duration = core::time::Duration::from_secs(1);

/// How long the network may take to start again. It is there after some seconds, and its old card is waited for up to ten.
const START_SECONDS: u64 = 60;

/// What is saved, or wished for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protections {
    pub threads: Threads,
    pub barrier: Barrier,
    pub branches: Branches,
    pub cards: NetworkCards,
}

impl Protections {
    pub const UNKNOWN: Self = Self {
        threads: Threads::Unknown,
        barrier: Barrier::Unknown,
        branches: Branches::Unknown,
        cards: NetworkCards::Unknown,
    };

    /// Whether Toren was started from a disk that it is installed on: only there it can be saved.
    pub fn known(self) -> bool {
        self.cards != NetworkCards::Unknown
    }

    fn values(self) -> [Value; 4] {
        [
            Value::Threads(self.threads),
            Value::Barrier(self.barrier),
            Value::Branches(self.branches),
            Value::NetworkCards(self.cards),
        ]
    }

    /// Whether some protection is less in `to`.
    pub fn lowered_in(self, to: Self) -> bool {
        let pairs = self.values().into_iter().zip(to.values());
        pairs
            .into_iter()
            .any(|(from, to)| Change { from, to }.lowers())
    }

    /// Only what is other than in `saved`; the rest is `Unknown`, which leaves it alone.
    fn request(self, saved: Self) -> Request {
        let mut ask = Self::UNKNOWN;
        if self.threads != saved.threads {
            ask.threads = self.threads;
        }
        if self.barrier != saved.barrier {
            ask.barrier = self.barrier;
        }
        if self.branches != saved.branches {
            ask.branches = self.branches;
        }
        if self.cards != saved.cards {
            ask.cards = self.cards;
        }
        Request::Protection(ask.threads, ask.barrier, ask.branches, ask.cards)
    }
}

pub struct Wishes<W> {
    worker: W,
    read: Box<dyn Fn() -> Option<Protections>>,
    /// `None` without an answer from the settings service.
    pub saved: Option<Protections>,
    /// `sys_info`'s bits, once asked for.
    pub facts: Option<u32>,
    busy: bool,
    /// Pressed while the worker was busy with something else.
    next: Option<Protections>,
    /// What waits for the user, and for how many seconds more.
    asked: Option<(Protections, u64)>,
    /// The wish is saved, and the kernel is asked what holds now.
    settled: bool,
    /// For so many seconds more the kernel is asked if the network has started again.
    starting: u64,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Wishes<W> {
    pub fn new(worker: W, read: impl Fn() -> Option<Protections> + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            saved: None,
            facts: None,
            busy: false,
            next: None,
            asked: None,
            settled: false,
            starting: 0,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// A wish waits for the user.
    pub fn waits(&self) -> bool {
        self.asked.is_some()
    }

    /// Something is to happen each [`TICK`].
    pub fn ticks(&self) -> bool {
        self.waits() || self.starting > 0
    }

    /// The user opened the page.
    pub fn open(&mut self) {
        if !self.ticks() {
            self.status = Status::None;
        }
        self.saved = (self.read)();
    }

    /// Ask what the kernel says about its protections.
    pub fn look(&mut self) {
        if !self.busy {
            self.worker.start(Request::Security);
            self.busy = true;
        }
    }

    pub fn ask(&mut self, wanted: Protections) {
        let Some(saved) = self.saved.filter(|saved| saved.known()) else {
            return;
        };
        self.status = Status::None;
        self.asked = None;
        self.starting = 0;
        self.settled = false;
        if self.busy {
            self.next = Some(wanted);
            return;
        }
        self.next = None;
        self.asked = Some((wanted, ASK_NS / 1_000_000_000));
        self.worker.start(wanted.request(saved));
        self.busy = true;
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        if !self.busy {
            return;
        }
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.busy = false;
        self.saved = (self.read)();
        match answer {
            Some(Answer::Security(facts)) => {
                self.facts = facts;
                self.tell_saved();
            }
            Some(Answer::Protection(Protected::Saved)) => self.settle(),
            Some(Answer::Protection(Protected::Asks)) => {
                self.status = Status::Good(ids::PROTECTION_ASKS, String::new());
            }
            _ if self.asked.is_some() => self.fail(ids::PROTECTION_NOT_SAVED),
            // Without the kernel's answer the page only shows less.
            _ => self.tell_saved(),
        }
        if let Some(next) = self.next.take() {
            self.ask(next);
        }
    }

    /// Each [`TICK`] while a wish waits: the user may have allowed it. Or while the network restarts: it may be there.
    pub fn tick(&mut self) {
        if self.starting > 0 && !self.busy {
            self.starting -= 1;
            self.look();
        }
        let Some((wanted, left)) = self.asked.filter(|_| !self.busy) else {
            return;
        };
        self.saved = (self.read)();
        if self.saved == Some(wanted) {
            self.settle();
        } else if left == 0 {
            self.fail(ids::PROTECTION_NOT_ALLOWED);
        } else {
            self.asked = Some((wanted, left - 1));
        }
    }

    /// The wish is saved. The kernel says if it holds already.
    fn settle(&mut self) {
        self.asked = None;
        self.settled = true;
        self.starting = 0;
        self.status = Status::None;
        self.look();
    }

    fn tell_saved(&mut self) {
        let first = core::mem::take(&mut self.settled);
        if !first && !matches!(self.status, Status::Good(ids::PROTECTION_STARTS, _)) {
            return;
        }
        if first {
            self.starting = START_SECONDS;
        }
        let holds = match (self.saved, self.facts) {
            (Some(saved), Some(facts)) => crate::security::holds(saved, facts),
            _ => Some(false),
        };
        let says = match holds {
            None if self.starting > 0 => ids::PROTECTION_STARTS,
            Some(true) => ids::PROTECTION_SAVED,
            _ => ids::PROTECTION_SAVED_LATER,
        };
        if says != ids::PROTECTION_STARTS {
            self.starting = 0;
        }
        self.status = Status::Good(says, String::new());
    }

    fn fail(&mut self, says: toren_gui::app::MsgId) {
        self.asked = None;
        self.status = Status::Failed(says, String::new());
    }
}

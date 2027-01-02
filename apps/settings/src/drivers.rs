// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Drivers: how far the driver is that a device of this computer needs and that does not come with Toren, and whether Toren
//! may fetch it (ADR-0071, section 3). Only a computer with such a device has the page.

use crate::appearance::{Msg as PageMsg, Status, Worker, heading};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{Align, Element, Length, MsgId, Role, Text, button, checkbox, label};
use toren_gui_proto::drivers::{Allowed, Kind, Request, State, Work, why};

/// How often the page asks how far it is.
pub const TICK: Duration = Duration::from_secs(1);
const MB: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    /// The user opened the page.
    Open,
    Tick,
    Fetch(bool),
    Again,
}

/// What the service said. `name` is not shown: the kind of device says more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    State(State<'static>),
    Yes(bool),
}

/// `None`: no answer.
pub type Asks = Box<dyn Worker<Request, Option<Told>>>;

pub struct Drivers {
    worker: Asks,
    /// The request that is running.
    asked: Option<Request>,
    /// A press meanwhile: done after that, not lost.
    waiting: Option<Request>,
    state: Option<State<'static>>,
    pub status: Status,
}

impl Drivers {
    pub fn new(worker: Asks) -> Self {
        Self {
            worker,
            asked: None,
            waiting: None,
            state: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    fn start(&mut self, request: Request) {
        self.worker.start(request);
        self.asked = Some(request);
    }

    pub fn update(&mut self, message: Msg) {
        let request = match message {
            Msg::Open | Msg::Tick => {
                if message == Msg::Open {
                    self.status = Status::None;
                }
                if !self.busy() {
                    self.start(Request::State);
                }
                return;
            }
            Msg::Fetch(on) => Request::Fetch(on),
            Msg::Again => Request::Again,
        };
        self.status = Status::None;
        if self.busy() {
            self.waiting = Some(request);
        } else {
            self.start(request);
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        let Some(asked) = self.asked else { return };
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.asked = None;
        match (asked, answer) {
            (Request::State, Some(Told::State(state))) => self.state = Some(state),
            (Request::State, _) => {
                self.status = Status::Failed(ids::DRIVERS_NO_ANSWER, String::new());
            }
            // The state says the rest.
            (_, Some(Told::Yes(true))) | (Request::Again, _) => self.start(Request::State),
            _ => self.status = Status::Failed(ids::DRIVERS_NOT_KEPT, String::new()),
        }
        if !self.busy()
            && let Some(press) = self.waiting.take()
        {
            self.start(press);
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let text = |text: Text, lines: u32| {
            label(text)
                .align(Align::Start)
                .length(Length::Fixed(22 * lines))
        };
        let allowed = self.state.map_or(Allowed::Unknown, |state| state.allowed);
        let on = match allowed {
            Allowed::Unknown => None,
            Allowed::Unasked | Allowed::Yes => Some(true),
            Allowed::No => Some(false),
        };
        let mut switch = checkbox(Text::id(ids::DRIVERS_FETCH), on == Some(true));
        if let Some(on) = on {
            switch = switch.on_press(PageMsg::Drivers(Msg::Fetch(!on)));
        }
        let mut page = vec![text(Text::id(ids::DRIVERS_HINT), 4)];
        if let Some(state) = &self.state {
            let (said, role) = said(state);
            page.push(heading(kind(state.kind)));
            page.push(text(said, 3).color(role).id("driver"));
        }
        page.push(switch.id("fetch-drivers"));
        page.push(text(Text::id(ids::DRIVERS_FETCH_HINT), 3).color(Role::TextDim));
        let can_try = |state: &State| {
            state.work == Work::Failed || state.work == Work::Waits && state.trouble != 0
        };
        if self.state.as_ref().is_some_and(can_try) {
            let again = button(Text::id(ids::DRIVERS_AGAIN));
            page.push(again.on_press(PageMsg::Drivers(Msg::Again)).id("again"));
        }
        page
    }
}

fn kind(kind: Kind) -> MsgId {
    match kind {
        Kind::Graphics => ids::DRIVER_GRAPHICS,
        Kind::Sound => ids::DRIVER_SOUND,
        Kind::Network => ids::DRIVER_NETWORK,
        Kind::Other => ids::DRIVER_OTHER,
    }
}

/// How far the driver is, or why it goes no further.
fn said(state: &State) -> (Text, Role) {
    let detail = state.trouble & !why::KIND;
    let (id, role) = match (state.work, state.trouble & why::KIND) {
        (Work::Runs, _) => (ids::DRIVER_RUNS, Role::Ok),
        (Work::Starts, _) => (ids::DRIVER_STARTS, Role::Text),
        (Work::Off, _) => (ids::DRIVER_OFF, Role::Text),
        (Work::Fetches, _) => {
            let megabytes = |bytes: u64| alloc::format!("{}", bytes / MB);
            let text = Text::id(ids::DRIVER_FETCHES)
                .with("done", megabytes(state.done))
                .with("of", megabytes(state.of));
            return (text, Role::Text);
        }
        (Work::Failed, why::STOPPED) => (ids::DRIVER_STOPPED_COMPUTER, Role::Warning),
        (Work::Failed, why::DEVICE) => (ids::DRIVER_NO_DEVICE, Role::Warning),
        (Work::Failed, _) => (ids::DRIVER_FAILED, Role::Warning),
        (Work::Waits, 0) => (ids::DRIVER_WAITS, Role::Text),
        (Work::Waits, why::OFFLINE) => (ids::DRIVER_OFFLINE, Role::Text),
        (Work::Waits, why::CONTENT) => (ids::DRIVER_WRONG, Role::Warning),
        (Work::Waits, why::NO_MEMORY) => (ids::DRIVER_NO_MEMORY, Role::Warning),
        (Work::Waits, why::NO_SPACE) => {
            let text = Text::id(ids::DRIVER_NO_SPACE).with("size", alloc::format!("{detail}"));
            return (text, Role::Warning);
        }
        (Work::Waits, kind) => {
            let id = match kind {
                why::SERVER => ids::DRIVER_NO_SERVER,
                _ => ids::DRIVER_NO_FOLDER,
            };
            let text = Text::id(id).with("code", alloc::format!("{detail}"));
            return (text, Role::Warning);
        }
    };
    (Text::id(id), role)
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Logs (ADR-0046): the switch for the hardware log, and all the logs as a file on a USB
//! stick. The log worker does both, and the page never sees a line of a log.

use crate::appearance::{Msg, Status, Worker};
use crate::ids;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Length, MsgId, Role, Text, TextSize, button, checkbox, label,
};
use toren_settings::logs::{Answer, Request, Trouble};

pub struct Logs<W> {
    worker: W,
    /// The request that is running.
    asked: Option<Request>,
    /// A press while the page asked for the state itself: done after that, not lost.
    waiting: Option<Request>,
    /// Whether the hardware log is on; `None` until the worker has said so.
    on: Option<bool>,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Logs<W> {
    pub fn new(worker: W) -> Self {
        Self {
            worker,
            asked: None,
            waiting: None,
            on: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    /// The user opened the page: something else can have turned the log on or off.
    pub fn open(&mut self) {
        if !self.busy() {
            self.status = Status::None;
            self.start(Request::State);
        }
    }

    fn start(&mut self, request: Request) {
        self.worker.start(request);
        self.asked = Some(request);
    }

    pub fn press(&mut self, request: Request) {
        match self.asked {
            Some(Request::State) => self.waiting = Some(request),
            Some(_) => {}
            None => {
                self.status = match request {
                    Request::Save => Status::Good(ids::LOGS_SAVING, String::new()),
                    _ => Status::None,
                };
                self.start(request);
            }
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        let Some(asked) = self.asked else { return };
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.asked = None;
        let failed = |id| Status::Failed(id, String::new());
        self.status = match (asked, answer) {
            (Request::State, Some(Answer::State(Some(on)))) => {
                self.on = Some(on);
                Status::None
            }
            (Request::Turn(on), Some(Answer::Turned { done: true, kept })) => {
                self.on = Some(on);
                if kept {
                    Status::None
                } else {
                    failed(ids::HARDWARE_LOG_NOT_KEPT)
                }
            }
            (Request::Turn(_), Some(Answer::Turned { done: false, .. })) => {
                failed(ids::HARDWARE_LOG_FAILED)
            }
            (Request::Save, Some(Answer::Save(Ok(name)))) => {
                Status::Good(ids::LOGS_SAVED, String::from(name.as_str()))
            }
            (Request::Save, Some(Answer::Save(Err(why)))) => failed(not_saved(why)),
            _ => failed(ids::LOGS_NO_ANSWER),
        };
        if let Some(press) = self.waiting.take() {
            self.press(press);
        }
    }

    pub fn view(&self) -> Vec<Element<'_, Msg>> {
        // Room for two lines in every language.
        let text = |id| {
            label(Text::id(id))
                .align(Align::Start)
                .length(Length::Fixed(44))
        };
        let mut switch = checkbox(Text::id(ids::HARDWARE_LOG), self.on == Some(true));
        if let Some(on) = self.on {
            switch = switch.on_press(Msg::Logs(Request::Turn(!on)));
        }
        vec![
            label(Text::id(ids::LOGS))
                .size(TextSize::Title)
                .align(Align::Start),
            text(ids::LOGS_HINT),
            switch.id("hardware-log"),
            text(ids::HARDWARE_LOG_HINT).color(Role::TextDim),
            text(ids::LOGS_SAVE_HINT),
            // Said before the press, since nothing can be undone by mouse or keyboard after it.
            text(ids::LOGS_SAVE_WARNING).color(Role::Warning),
            button(Text::id(ids::LOGS_SAVE))
                .on_press(Msg::Logs(Request::Save))
                .id("save-logs"),
        ]
    }
}

fn not_saved(why: Trouble) -> MsgId {
    match why {
        Trouble::NoPartition => ids::LOGS_NO_STICK,
        Trouble::TwoPartitions => ids::LOGS_TWO_STICKS,
        Trouble::Unusable => ids::LOGS_STICK_UNUSABLE,
        Trouble::NoAnswer => ids::LOGS_STICK_SILENT,
        Trouble::Busy => ids::LOGS_BUSY,
        Trouble::UsbOff => ids::LOGS_USB_OFF,
        Trouble::Other => ids::LOGS_NOT_SAVED,
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{CloseDecision, CompositorEvent};

const REOPEN_PROMPT_NS: u64 = 5_000_000_000;
const TIMEOUT_NS: u64 = 5_000_000_000;

#[derive(Default)]
pub struct Close {
    outstanding: Option<Outstanding>,
    keep_open_at: Option<u64>,
    closed: bool,
    notified: bool,
}

struct Outstanding {
    serial: u64,
    deadline: Option<u64>,
    delivered: bool,
    prompt: bool,
}

impl Close {
    pub fn request(&mut self, serial: u64, now: u64) {
        if let Some(request) = &mut self.outstanding {
            request.prompt = true;
            request.deadline = None;
        } else if !self.closed {
            let prompt = self
                .keep_open_at
                .take()
                .is_some_and(|at| now.saturating_sub(at) < REOPEN_PROMPT_NS);
            self.outstanding = Some(Outstanding {
                serial,
                deadline: (!prompt).then(|| now.saturating_add(TIMEOUT_NS).min(u64::MAX - 1)),
                delivered: false,
                prompt,
            });
        }
    }

    pub fn deadline(&self) -> Option<u64> {
        self.outstanding.as_ref()?.deadline
    }

    pub fn expire(&mut self, now: u64) {
        if let Some(request) = &mut self.outstanding
            && request.deadline.is_some_and(|deadline| now >= deadline)
        {
            request.deadline = None;
            request.prompt = true;
        }
    }

    pub fn prompt(&self) -> bool {
        self.outstanding
            .as_ref()
            .is_some_and(|request| request.prompt)
    }

    pub fn wait(&mut self) {
        if let Some(request) = &mut self.outstanding {
            request.prompt = false;
        }
    }

    pub fn confirm(&mut self) -> bool {
        if !self.prompt() {
            return false;
        }
        self.finish();
        true
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn accepts(&self, serial: u64) -> bool {
        self.outstanding
            .as_ref()
            .is_some_and(|request| request.serial == serial && request.delivered)
    }

    pub fn answer(&mut self, decision: CloseDecision, now: u64) {
        match decision {
            CloseDecision::Close => self.finish(),
            CloseDecision::KeepOpen if !self.prompt() => {
                self.outstanding = None;
                self.keep_open_at = Some(now);
            }
            CloseDecision::KeepOpen => {}

            CloseDecision::Pending => {
                if let Some(request) = &mut self.outstanding {
                    request.deadline = None;
                }
            }
        }
    }

    fn finish(&mut self) {
        self.outstanding = None;
        self.closed = true;
    }

    pub fn event(&self) -> Option<CompositorEvent> {
        if self.closed && !self.notified {
            return Some(CompositorEvent::SurfaceClosed);
        }
        let request = self.outstanding.as_ref()?;
        (!request.delivered).then_some(CompositorEvent::CloseRequested {
            serial: request.serial,
        })
    }

    pub fn delivered(&mut self, event: CompositorEvent) {
        match event {
            CompositorEvent::SurfaceClosed => self.notified = true,
            CompositorEvent::CloseRequested { serial } => {
                if let Some(request) = &mut self.outstanding
                    && request.serial == serial
                {
                    request.delivered = true;
                }
            }
            _ => {}
        }
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::{CompositorEvent, Damage, WindowState};

const RETRY_NS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub area: Damage,
    pub state: WindowState,
    // The buffer epoch changes only when pixel dimensions change.
    pub epoch: u64,
}

#[derive(Clone, Copy)]
pub struct Pending {
    pub serial: u64,
    pub geometry: Geometry,
    sent: bool,
    queued: bool,
    deadline: Option<u64>,
}

pub struct Resize {
    pub active: Geometry,
    pending: Option<Pending>,
}

impl Resize {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            active: Geometry {
                area: Damage {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                state: WindowState::Normal,
                epoch: 0,
            },
            pending: None,
        }
    }

    pub fn configure(&mut self, serial: u64, area: Damage, state: WindowState) {
        self.pending = Some(Pending {
            serial,
            geometry: Geometry {
                area,
                state,
                epoch: if area == self.active.area {
                    self.active.epoch
                } else {
                    serial
                },
            },
            sent: false,
            queued: true,
            deadline: None,
        });
    }

    pub fn keeps_epoch(&self, epoch: u64) -> bool {
        epoch == self.active.epoch
            || self
                .pending
                .is_some_and(|pending| pending.geometry.epoch == epoch)
    }

    pub fn registration(&self) -> Geometry {
        self.pending
            .filter(|p| p.sent)
            .map_or(self.active, |p| p.geometry)
    }

    pub fn ack(&self, serial: u64) -> Option<Geometry> {
        self.pending
            .filter(|p| p.sent && p.serial == serial)
            .map(|p| p.geometry)
    }

    pub fn event(&self) -> Option<CompositorEvent> {
        let p = self.pending.filter(|p| p.queued)?;
        Some(CompositorEvent::Configure {
            width: p.geometry.area.width,
            height: p.geometry.area.height,
            serial: p.serial,
            state: p.geometry.state,
            scale: crate::scale::percent(),
        })
    }

    pub fn deadline(&self) -> Option<u64> {
        self.pending?.deadline
    }

    pub fn expire(&mut self, now: u64) {
        if let Some(p) = &mut self.pending
            && p.deadline.is_some_and(|at| now >= at)
        {
            p.queued = true;
            p.deadline = None;
        }
    }

    pub fn delivered(&mut self, event: CompositorEvent, now: u64) {
        if let CompositorEvent::Configure { serial, .. } = event
            && let Some(p) = &mut self.pending
            && p.serial == serial
        {
            p.sent = true;
            p.queued = false;
            p.deadline = Some(now.saturating_add(RETRY_NS).min(u64::MAX - 1));
        }
    }

    pub fn commit(&mut self, geometry: Geometry) {
        self.active = geometry;
        self.pending = None;
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }
}

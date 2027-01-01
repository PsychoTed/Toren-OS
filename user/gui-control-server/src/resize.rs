// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::scale::Setup;
use toren_gui_proto::{CompositorEvent, Damage, WindowState};

const RETRY_NS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub area: Damage,
    pub state: WindowState,
    /// The scale and the resolution that the pixels are drawn for.
    pub setup: Setup,
    // The buffer epoch changes only when pixel dimensions change.
    pub epoch: u64,
}

impl Geometry {
    /// Whether the same pixels do for both.
    pub fn shows_same(&self, other: Geometry) -> bool {
        (self.area, self.setup.percent) == (other.area, other.setup.percent)
    }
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
                setup: Setup::current(),
                epoch: 0,
            },
            pending: None,
        }
    }

    /// The same in this state from the start.
    pub fn in_state(mut self, state: WindowState) -> Self {
        self.active.state = state;
        self
    }

    pub fn configure(&mut self, serial: u64, area: Damage, state: WindowState) {
        self.pending = Some(Pending {
            serial,
            geometry: Geometry {
                area,
                state,
                setup: Setup::current(),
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
            scale: p.geometry.setup.percent,
        })
    }

    /// Whether what the client was last asked to draw is for another scale or resolution than the
    /// one in use.
    pub fn outdated(&self) -> bool {
        self.pending.map_or(self.active, |p| p.geometry).setup != Setup::current()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_scale_asks_for_new_pixels_even_at_the_same_size() {
        let mut resize = Resize::new(1920, 1080);
        assert!(!resize.outdated());
        // It was drawn before the scale changed to the one in use.
        resize.active.setup.percent = 150;
        assert!(resize.outdated());
        let area = resize.active.area;
        resize.configure(7, area, WindowState::Fullscreen);
        assert!(!resize.outdated());
        let now = resize.event().unwrap();
        assert!(matches!(now, CompositorEvent::Configure { scale: 100, .. }));
        resize.delivered(now, 0);
        let geometry = resize.ack(7).unwrap();
        assert!(!geometry.shows_same(resize.active));
        // The buffers still fit.
        assert_eq!(geometry.epoch, resize.active.epoch);
        resize.commit(geometry);
        assert!(!resize.outdated());
        // What it was asked for before the change is no answer either.
        resize.configure(8, area, WindowState::Normal);
        resize.pending.as_mut().unwrap().geometry.setup.percent = 150;
        assert!(resize.outdated());
    }

    #[test]
    fn another_resolution_asks_for_a_new_size_at_the_same_scale() {
        let mut resize = Resize::new(600, 620);
        resize.active.setup.resolution = 50;
        assert!(resize.outdated());
        resize.configure(7, resize.active.area, WindowState::Normal);
        assert!(!resize.outdated());
        // The app may answer with the pixels it has if the size is the same.
        let now = resize.event().unwrap();
        resize.delivered(now, 0);
        assert!(resize.ack(7).unwrap().shows_same(resize.active));
    }
}

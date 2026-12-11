// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "support/lifecycle.rs"]
mod lifecycle;

use lifecycle::{Driver, SIZE};
use toren_gui::{Event, FrameId, headless::Headless};

struct Display {
    surface: Headless,
    displayed: Option<Vec<[u8; 4]>>,
}

impl Driver for Display {
    fn surface(&mut self) -> &mut Headless {
        &mut self.surface
    }

    fn present(&mut self, frame: FrameId) -> Option<Event> {
        let pixels = self.surface.pixels(frame).ok().map(<[_]>::to_vec);
        let event = self.surface.present(frame, 0).unwrap()?;
        self.displayed = Some(pixels.expect("presented frame must be readable"));
        Some(event)
    }

    fn displayed(&self) -> Option<&[[u8; 4]]> {
        self.displayed.as_deref()
    }

    fn disconnect(&mut self) -> Event {
        self.displayed = None;
        self.surface.disconnect().unwrap()
    }
}

#[test]
fn headless_lifecycle() {
    lifecycle::run(&mut Display {
        surface: Headless::new(SIZE).unwrap(),
        displayed: None,
    });
}

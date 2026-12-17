// SPDX-License-Identifier: MIT OR Apache-2.0

const SECOND: u64 = 1_000_000_000;

fn clock_label(seconds: Option<u64>) -> [u8; 12] {
    let Some(seconds) = seconds.filter(|&seconds| seconds < 86_400) else {
        return *b"--:--:-- RTC";
    };
    fn digits(value: u64) -> [u8; 2] {
        [b'0' + (value / 10) as u8, b'0' + (value % 10) as u8]
    }
    let [h1, h2] = digits(seconds / 3600);
    let [m1, m2] = digits((seconds / 60) % 60);
    let [s1, s2] = digits(seconds % 60);
    [h1, h2, b':', m1, m2, b':', s1, s2, b' ', b'R', b'T', b'C']
}

fn next_tick(now: u64) -> u64 {
    let second = now / SECOND;
    // The syscall reserves u64::MAX for its other deadline representation.
    (second + 1).saturating_mul(SECOND).min(u64::MAX - 1)
}

use crate::{
    placement::{Point, WIDTH},
    rect::Rect,
};

const CLOCK_HEIGHT: u32 = 16;
const TRUST_MARGIN: u32 = 8;

#[derive(Default)]
struct ClockPlacement {
    position: Option<(u16, u16)>,
    grab: Option<Point>,
    before_drag: Option<(u16, u16)>,
}

impl ClockPlacement {
    fn rect(&self, width: u32, panel_y: u32) -> Rect {
        let max_x = width.saturating_sub(WIDTH).min(u32::from(u16::MAX));
        let max_y = panel_y
            .saturating_sub(CLOCK_HEIGHT)
            .min(u32::from(u16::MAX - 1));
        match self.position.filter(|_| max_y >= TRUST_MARGIN) {
            Some((x, y)) => Rect(
                u32::from(x).min(max_x),
                u32::from(y).clamp(TRUST_MARGIN, max_y),
                WIDTH,
                CLOCK_HEIGHT,
            ),
            None => Rect(
                width.saturating_sub(WIDTH),
                panel_y + 4,
                WIDTH,
                CLOCK_HEIGHT,
            ),
        }
    }

    fn press(&mut self, cursor: Point, rect: Rect) -> bool {
        if rect.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_none() {
            return false;
        }
        self.before_drag = self.position;
        self.grab = Some(Point(cursor.0 - rect.0, cursor.1 - rect.1));
        true
    }

    fn motion(&mut self, cursor: Point, width: u32, panel_y: u32) {
        let Some(Point(dx, dy)) = self.grab else {
            return;
        };
        if cursor.1 >= panel_y {
            self.position = None;
        } else {
            let x = cursor.0.saturating_sub(dx).min(u32::from(u16::MAX));
            let y = cursor.1.saturating_sub(dy).min(u32::from(u16::MAX - 1));
            self.position = Some((x as u16, y as u16));
            let Rect(x, y, ..) = self.rect(width, panel_y);
            self.position = Some((x as u16, y as u16));
        }
    }
}

#[cfg(target_os = "none")]
mod native {
    use super::{ClockPlacement, Point, Rect, SECOND, clock_label, next_tick};
    use crate::desktop_settings::Writer;
    use crate::display::Display;
    use libtoren::Error;

    const PANEL_HEIGHT: usize = 24;
    pub const BACKGROUND: [u8; 3] = [0x10, 0x14, 0x1c];
    pub const PANEL: [u8; 3] = [0x1c, 0x24, 0x30];
    const TEXT: [u8; 3] = [0xc8, 0xcc, 0xd4];

    pub struct Desktop {
        panel_y: usize,
        #[cfg(feature = "bundled-wallpaper")]
        wallpaper: crate::wallpaper_cache::Cache,
        clock_second: Option<u64>,
        retrying_clock: bool,
        label: [u8; 12],
        clock: ClockPlacement,
        writer: Option<Writer>,
    }

    impl Desktop {
        pub fn new(display: &Display, source: Option<libtoren::Handle>) -> Result<Self, Error> {
            let panel_y = (display.output().height as usize)
                .checked_sub(PANEL_HEIGHT)
                .ok_or(Error::InvalidArgument)?;
            let mut desktop = Self {
                panel_y,
                #[cfg(feature = "bundled-wallpaper")]
                wallpaper: Default::default(),
                clock_second: None,
                retrying_clock: false,
                label: clock_label(None),
                clock: Default::default(),
                writer: None,
            };
            if let Some(handle) = source {
                #[cfg(feature = "bundled-wallpaper")]
                {
                    let output = display.output();
                    if desktop
                        .wallpaper
                        .load(handle, output.width, output.height, panel_y as u32)
                        .is_err()
                    {
                        let _ = libtoren::debug_write(
                            "gui-desktop: wallpaper unavailable; using solid background\n",
                        );
                    }
                }
                #[cfg(not(feature = "bundled-wallpaper"))]
                let _ = handle.close();
            }
            desktop.paint_background(display)?;
            display.fill_band(panel_y, PANEL_HEIGHT, PANEL)?;
            Ok(desktop)
        }

        pub fn paint_background(&self, display: &Display) -> Result<(), Error> {
            #[cfg(feature = "bundled-wallpaper")]
            if self.wallpaper.paint(display, self.panel_y as u32)? {
                return Ok(());
            }
            display.fill_band(0, self.panel_y, BACKGROUND)
        }

        pub fn load_settings(&mut self, handle: Option<libtoren::Handle>) {
            if let Some(handle) = handle {
                (self.writer, self.clock.position) = Writer::load(handle);
            }
        }

        pub fn clock_rect(&self, width: u32) -> Rect {
            self.clock.rect(width, self.panel_y as u32)
        }

        pub fn clock_motion(&mut self, cursor: Point, width: u32) {
            self.clock.motion(cursor, width, self.panel_y as u32);
        }

        pub fn clock_button(&mut self, pressed: bool, cursor: Point, width: u32) -> bool {
            let Some(writer) = &self.writer else {
                return false;
            };
            if pressed {
                return self.clock.press(cursor, self.clock_rect(width));
            }
            if self.clock.grab.take().is_some() {
                if self.clock.position != self.clock.before_drag {
                    writer.save(self.clock.position);
                }
                return true;
            }
            false
        }

        pub fn paint_clock(
            &self,
            display: &Display,
            scratch: &mut [u8; crate::pixels::BYTES],
        ) -> Result<(), Error> {
            let text = core::str::from_utf8(&self.label).map_err(|_| Error::InvalidArgument)?;
            let Rect(x, y, ..) = self.clock_rect(display.output().width);
            display.present_panel_label(x as usize, y as usize, text, PANEL, TEXT, scratch)
        }

        pub fn refresh_clock(&mut self, now: u64) -> (u64, bool) {
            let second = now / SECOND;
            if self.clock_second != Some(second) {
                let time = libtoren::wall_clock_get();
                if time == Err(Error::WouldBlock) && !self.retrying_clock {
                    // A periodic wake can align with the RTC update window.
                    // Retry once outside it without flashing the placeholder.
                    self.retrying_clock = true;
                    return (now.saturating_add(5_000_000).min(u64::MAX - 1), false);
                }
                self.retrying_clock = false;
                self.label = clock_label(time.ok());
                self.clock_second = Some(second);
                return (next_tick(now), true);
            }
            (next_tick(now), false)
        }
    }
}

#[cfg(target_os = "none")]
pub use native::{BACKGROUND, Desktop, PANEL};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_a_restored_clock_to_the_output_and_away_from_the_trusted_margin() {
        let mut clock = ClockPlacement {
            position: Some((u16::MAX, u16::MAX - 1)),
            grab: None,
            before_drag: None,
        };
        assert_eq!(clock.rect(640, 456), Rect(448, 440, WIDTH, 16));
        clock.position = Some((0, 0));
        assert_eq!(clock.rect(640, 456), Rect(0, 8, WIDTH, 16));
        assert!(clock.press(Point(10, 12), clock.rect(640, 456)));
        clock.motion(Point(639, 455), 640, 456);
        assert_eq!(clock.position, Some((448, 440)));
        clock.motion(Point(639, 456), 640, 456);
        assert_eq!(clock.position, None);
    }

    #[test]
    fn clock_formats_rtc_and_advances_on_monotonic_second_boundaries() {
        assert_eq!(&clock_label(Some(0)), b"00:00:00 RTC");
        assert_eq!(&clock_label(Some(3723)), b"01:02:03 RTC");
        assert_eq!(&clock_label(Some(86_400)), b"--:--:-- RTC");
        assert_eq!(&clock_label(None), b"--:--:-- RTC");
        assert_eq!(next_tick(SECOND - 1), SECOND);
        assert_eq!(next_tick(SECOND), 2 * SECOND);
        assert_eq!(next_tick(u64::MAX - 2), u64::MAX - 1);
    }
}

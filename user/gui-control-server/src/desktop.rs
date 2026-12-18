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

#[cfg(target_os = "none")]
const CLOCK_HEIGHT: u32 = 16;
/// "hh:mm:ss RTC" in the 7-pixel monospace raster, plus 4 px before and
/// 8 px after it.
#[cfg(target_os = "none")]
const CLOCK_WIDTH: u32 = 4 + 12 * 7 + 8;

#[cfg(target_os = "none")]
mod native {
    use super::{CLOCK_HEIGHT, CLOCK_WIDTH, SECOND, clock_label, next_tick};
    use crate::components::{Component, Output, Release};
    use crate::desktop_settings::{Layout, Writer};
    use crate::display::Display;
    use crate::launcher::Menu;
    use crate::placement::{Point, TASK, TOP_BAR};
    use crate::rect::Rect;
    use crate::tray;
    use libtoren::Error;
    use toren_settings::{Component as Id, Look};

    const PANEL_HEIGHT: usize = 24;
    pub const BACKGROUND: [u8; 3] = [0x10, 0x14, 0x1c];
    pub const PANEL: [u8; 3] = [0x1c, 0x24, 0x30];
    const TEXT: [u8; 3] = [0xc8, 0xcc, 0xd4];
    /// Tray icons whose status service does not exist yet (ADR-0031 s3).
    const TRAY_IDLE: [u8; 3] = [0x5a, 0x64, 0x74];

    pub struct Desktop {
        panel_y: usize,
        #[cfg(feature = "bundled-wallpaper")]
        wallpaper: crate::wallpaper_cache::Cache,
        clock_second: Option<u64>,
        retrying_clock: bool,
        label: [u8; 12],
        width: u32,
        clock: Component,
        apps: Component,
        clock_look: Look,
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
                width: display.output().width,
                clock: Component::new(Point(CLOCK_WIDTH, CLOCK_HEIGHT), false),
                apps: Component::new(Point(TASK - 1, TOP_BAR), true),
                clock_look: Look::Panel,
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
            desktop.paint_top_bar(display)?;
            display.fill_band(panel_y, PANEL_HEIGHT, PANEL)?;
            Ok(desktop)
        }

        /// The top bar (ADR-0031 section 1): its band and the tray. The
        /// Apps button and the clock are components drawn on top of it.
        pub fn paint_top_bar(&self, display: &Display) -> Result<(), Error> {
            display.fill_rect(0, 0, self.width, TOP_BAR, PANEL)?;
            let Rect(right, top, ..) = self.clock_dock();
            for (index, item) in tray::ITEMS.iter().enumerate() {
                if let Some(Rect(x, y, ..)) = tray::rect(index, right, top) {
                    display.shape_icon(x, y, item.shape(), TRAY_IDLE, PANEL);
                }
            }
            Ok(())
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
                let Layout {
                    clock,
                    apps,
                    clock_look,
                } = Layout::load(handle);
                (self.clock.placement, self.apps.placement) = (clock, apps);
                self.clock_look = clock_look;
                // Locked or unreadable layouts are shown but never moved.
                self.writer = Layout::writable(handle)
                    .then(|| Writer::start(handle).ok())
                    .flatten();
                // Store a layout from a larger output: both components at
                // the far corners. The next boot must clamp them on screen.
                #[cfg(feature = "test-layout-seed")]
                if let Some(writer) = &self.writer {
                    use toren_settings::{FRACTION, Placement};
                    writer.save(
                        Id::AppsButton,
                        Placement::Free {
                            x: FRACTION,
                            y: FRACTION,
                        },
                    );
                    writer.save(Id::Clock, Placement::Free { x: FRACTION, y: 0 });
                    writer.save_look(Look::Transparent);
                }
            }
        }

        pub fn output(&self) -> Output {
            let panel_y = self.panel_y as u32;
            Output {
                width: self.width,
                height: panel_y + PANEL_HEIGHT as u32,
                top: TOP_BAR,
                panel_y,
            }
        }

        fn clock_dock(&self) -> Rect {
            Rect(
                self.width.saturating_sub(CLOCK_WIDTH),
                (TOP_BAR - CLOCK_HEIGHT) / 2,
                CLOCK_WIDTH,
                CLOCK_HEIGHT,
            )
        }

        pub fn clock_rect(&self) -> Rect {
            self.clock.rect(self.output(), self.clock_dock())
        }

        pub fn apps_rect(&self) -> Rect {
            self.apps.rect(self.output(), Menu::BUTTON)
        }

        /// Start a move. Returns true when the press belongs to the clock;
        /// a press on the Apps button also reaches the menu, which opens it
        /// unless the pointer moves past the drag threshold.
        pub fn press(&mut self, cursor: Point) -> bool {
            if self.writer.is_none() {
                return false;
            }
            if self.apps.press(cursor, self.apps_rect()) {
                return false;
            }
            self.clock.press(cursor, self.clock_rect())
        }

        /// Returns true once the Apps button has started to move.
        pub fn motion(&mut self, cursor: Point) -> bool {
            let output = self.output();
            let dock = self.clock_dock();
            self.clock.motion(cursor, output, dock);
            self.apps.motion(cursor, output, Menu::BUTTON);
            self.apps.moving()
        }

        /// End a move. Returns true when the release ended one, so it must
        /// not reach the menu or the windows.
        pub fn release(&mut self) -> bool {
            let mut consumed = false;
            for (id, component) in [
                (Id::Clock, &mut self.clock),
                (Id::AppsButton, &mut self.apps),
            ] {
                match component.release() {
                    Release::Moved(placement) => {
                        if let Some(writer) = &self.writer {
                            writer.save(id, placement);
                        }
                        consumed = true;
                    }
                    Release::Unchanged => consumed = true,
                    Release::Click | Release::Ignored => {}
                }
            }
            consumed
        }

        pub fn paint_clock(
            &self,
            display: &Display,
            scratch: &mut [u8; crate::pixels::BYTES],
        ) -> Result<(), Error> {
            let text = core::str::from_utf8(&self.label).map_err(|_| Error::InvalidArgument)?;
            let Rect(x, y, width, _) = self.clock_rect();
            if self.clock_look == Look::Transparent {
                // Composed over the background like window titles; the
                // caller repaints the clock's rect underneath first.
                return display.desktop_text(x, y, width, text);
            }
            display.present_panel_label(
                x as usize,
                y as usize,
                CLOCK_WIDTH as usize,
                text,
                [PANEL, TEXT],
                scratch,
            )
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

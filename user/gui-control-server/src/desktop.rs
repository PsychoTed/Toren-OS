// SPDX-License-Identifier: MIT OR Apache-2.0

const SECOND: u64 = 1_000_000_000;

fn clock_label(seconds: Option<u64>) -> [u8; 12] {
    let Some(seconds) = seconds.filter(|&seconds| seconds < 86_400) else {
        return *b"--:--:-- UTC";
    };
    fn digits(value: u64) -> [u8; 2] {
        [b'0' + (value / 10) as u8, b'0' + (value % 10) as u8]
    }
    let [h1, h2] = digits(seconds / 3600);
    let [m1, m2] = digits((seconds / 60) % 60);
    let [s1, s2] = digits(seconds % 60);
    [h1, h2, b':', m1, m2, b':', s1, s2, b' ', b'U', b'T', b'C']
}

fn next_tick(now: u64) -> u64 {
    let second = now / SECOND;
    // The syscall reserves u64::MAX for its other deadline representation.
    (second + 1).saturating_mul(SECOND).min(u64::MAX - 1)
}

#[cfg(target_os = "none")]
mod native {
    use super::{SECOND, clock_label, next_tick};
    use crate::display::Display;
    use libtoren::Error;

    const PANEL_HEIGHT: usize = 24;
    const BACKGROUND: [u8; 3] = [0x10, 0x14, 0x1c];
    const PANEL: [u8; 3] = [0x1c, 0x24, 0x30];
    const TEXT: [u8; 3] = [0xc8, 0xcc, 0xd4];

    pub struct Desktop {
        panel_y: usize,
        clock_second: Option<u64>,
        retrying_clock: bool,
    }

    impl Desktop {
        pub fn new(display: &Display) -> Result<Self, Error> {
            let panel_y = (display.output().height as usize)
                .checked_sub(PANEL_HEIGHT)
                .ok_or(Error::InvalidArgument)?;
            display.fill_band(0, panel_y, BACKGROUND)?;
            display.fill_band(panel_y, PANEL_HEIGHT, PANEL)?;
            Ok(Self {
                panel_y,
                clock_second: None,
                retrying_clock: false,
            })
        }

        pub fn refresh_clock(
            &mut self,
            display: &Display,
            now: u64,
            scratch: &mut [u8; crate::pixels::BYTES],
        ) -> Result<u64, Error> {
            let second = now / SECOND;
            if self.clock_second != Some(second) {
                let time = libtoren::wall_clock_get();
                if time == Err(Error::WouldBlock) && !self.retrying_clock {
                    // A periodic wake can align with the RTC update window.
                    // Retry once outside it without flashing the placeholder.
                    self.retrying_clock = true;
                    return Ok(now.saturating_add(5_000_000).min(u64::MAX - 1));
                }
                self.retrying_clock = false;
                let label = clock_label(time.ok());
                let text = core::str::from_utf8(&label).map_err(|_| Error::InvalidArgument)?;
                display.present_panel_label(self.panel_y + 4, text, PANEL, TEXT, scratch)?;
                self.clock_second = Some(second);
            }
            Ok(next_tick(now))
        }
    }
}

#[cfg(target_os = "none")]
pub use native::Desktop;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats_utc_and_advances_on_monotonic_second_boundaries() {
        assert_eq!(&clock_label(Some(0)), b"00:00:00 UTC");
        assert_eq!(&clock_label(Some(3723)), b"01:02:03 UTC");
        assert_eq!(&clock_label(Some(86_400)), b"--:--:-- UTC");
        assert_eq!(&clock_label(None), b"--:--:-- UTC");
        assert_eq!(next_tick(SECOND - 1), SECOND);
        assert_eq!(next_tick(SECOND), 2 * SECOND);
        assert_eq!(next_tick(u64::MAX - 2), u64::MAX - 1);
    }
}

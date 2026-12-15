// SPDX-License-Identifier: MIT OR Apache-2.0

const SECOND: u64 = 1_000_000_000;

fn clock_label(seconds: u64) -> [u8; 19] {
    fn digits(value: u64) -> [u8; 2] {
        [b'0' + (value / 10) as u8, b'0' + (value % 10) as u8]
    }

    let mut label = *b"Up 000000d 00:00:00";
    let mut days = seconds / 86_400;
    for digit in label[3..9].iter_mut().rev() {
        *digit = b'0' + (days % 10) as u8;
        days /= 10;
    }
    label[11..13].copy_from_slice(&digits((seconds / 3600) % 24));
    label[14..16].copy_from_slice(&digits((seconds / 60) % 60));
    label[17..19].copy_from_slice(&digits(seconds % 60));
    label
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
                let label = clock_label(second);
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
    fn clock_formats_uptime_and_advances_on_second_boundaries() {
        assert_eq!(&clock_label(0), b"Up 000000d 00:00:00");
        assert_eq!(&clock_label(3723), b"Up 000000d 01:02:03");
        assert_eq!(&clock_label(86_400), b"Up 000001d 00:00:00");
        assert_eq!(next_tick(SECOND - 1), SECOND);
        assert_eq!(next_tick(SECOND), 2 * SECOND);
        assert_eq!(next_tick(u64::MAX - 2), u64::MAX - 1);
    }
}

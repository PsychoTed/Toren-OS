// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a program can set on its terminal (`tcgetattr`, `tcsetattr`).

use linux_raw_sys::general as raw;

/// How many bytes the kernel's `struct termios` has.
pub(crate) const SIZE: usize = 36;

/// The settings of a terminal, in the numbers of Linux. All are kept for the program; the methods are for
/// those that the host has to follow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Terminal {
    input: u32,
    output: u32,
    control: u32,
    local: u32,
    line: u8,
    special: [u8; raw::NCCS as usize],
}

/// As a new terminal on Linux.
impl Default for Terminal {
    fn default() -> Terminal {
        let mut special = [0; raw::NCCS as usize];
        // Ctrl+C, \, U, D, Q, S, Z, R, O, W, V, and what the key Backspace sends.
        for (key, value) in [
            (raw::VINTR, 3),
            (raw::VQUIT, 28),
            (raw::VERASE, 127),
            (raw::VKILL, 21),
            (raw::VEOF, 4),
            (raw::VMIN, 1),
            (raw::VSTART, 17),
            (raw::VSTOP, 19),
            (raw::VSUSP, 26),
            (raw::VREPRINT, 18),
            (raw::VDISCARD, 15),
            (raw::VWERASE, 23),
            (raw::VLNEXT, 22),
        ] {
            if let Some(at) = special.get_mut(key as usize) {
                *at = value;
            }
        }
        Terminal {
            input: raw::ICRNL | raw::IXON,
            output: raw::OPOST | raw::ONLCR,
            control: raw::B38400 | raw::CS8 | raw::CREAD,
            local: raw::ISIG
                | raw::ICANON
                | raw::ECHO
                | raw::ECHOE
                | raw::ECHOK
                | raw::ECHOCTL
                | raw::ECHOKE
                | raw::IEXTEN,
            line: 0,
            special,
        }
    }
}

impl Terminal {
    pub(crate) fn input(&self, flag: u32) -> bool {
        self.input & flag == flag
    }

    pub(crate) fn output(&self, flag: u32) -> bool {
        self.output & flag == flag
    }

    pub(crate) fn local(&self, flag: u32) -> bool {
        self.local & flag == flag
    }

    /// The byte of a special key, such as `VINTR`, unless it is switched off.
    pub(crate) fn key(&self, key: u32) -> Option<u8> {
        self.special.get(key as usize).copied().filter(|b| *b != 0)
    }

    /// How many bytes a read of single keys waits for. With a time between keys the first one is enough.
    pub(crate) fn least(&self) -> usize {
        let least = self.key(raw::VMIN).unwrap_or(0);
        usize::from(least.min(self.key(raw::VTIME).map_or(least, |_| 1)))
    }

    /// The program gets whole lines, which can be corrected until then. Else it gets each key at once.
    pub fn lines(&self) -> bool {
        self.local & raw::ICANON != 0
    }

    /// What is typed is shown.
    pub fn echo(&self) -> bool {
        self.local & raw::ECHO != 0
    }

    /// A program in the background may not write.
    pub(crate) fn stops_writers(&self) -> bool {
        self.local & raw::TOSTOP != 0
    }

    /// Ctrl+C interrupts. Else it is a key like others.
    pub fn signals(&self) -> bool {
        self.local & raw::ISIG != 0
    }

    /// The key Enter gives a line feed. Else it gives a carriage return.
    pub fn enter_is_line_feed(&self) -> bool {
        self.input & raw::ICRNL != 0
    }

    /// How long a read waits for the first key, in nanoseconds, if it does not wait for ever.
    pub(crate) fn patience(&self) -> Option<u64> {
        let special = |key: u32| self.special.get(key as usize).copied().unwrap_or(0);
        let limited = !self.lines() && special(raw::VMIN) == 0;
        // In tenths of a second.
        limited.then(|| u64::from(special(raw::VTIME)).saturating_mul(100_000_000))
    }

    pub(crate) fn to_bytes(self) -> [u8; SIZE] {
        let mut bytes = [0; SIZE];
        let flags = [self.input, self.output, self.control, self.local];
        let flags = flags.into_iter().flat_map(u32::to_le_bytes);
        let all = flags.chain([self.line]).chain(self.special);
        for (to, byte) in bytes.iter_mut().zip(all) {
            *to = byte;
        }
        bytes
    }

    pub(crate) fn from_bytes(bytes: [u8; SIZE]) -> Terminal {
        let mut rest = bytes.into_iter();
        let mut next = || rest.next().unwrap_or(0);
        let mut flags = || u32::from_le_bytes([next(), next(), next(), next()]);
        Terminal {
            input: flags(),
            output: flags(),
            control: flags(),
            local: flags(),
            line: next(),
            special: core::array::from_fn(|_| next()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a new pseudo-terminal answers on Linux.
    #[test]
    fn as_on_linux() {
        let bytes = Terminal::default().to_bytes();
        let flags = [0x500_u32, 5, 0xBF, 0x8A3B];
        let expected: Vec<u8> = flags.into_iter().flat_map(u32::to_le_bytes).collect();
        assert_eq!(bytes[..16], expected);
        let special = [
            0, 3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0,
        ];
        assert_eq!(bytes[16..], special);
        assert_eq!(Terminal::from_bytes(bytes), Terminal::default());
        let all: [u8; SIZE] = core::array::from_fn(|i| i as u8 + 1);
        assert_eq!(Terminal::from_bytes(all).to_bytes(), all);
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! The computer's own list of what it can start (UEFI 2.10, 3.1): the variables `BootOrder` and
//! `Boot0000` to `BootFFFF`. Shared with `#[path]` by the two programs in `boot/selector`, which read and
//! write the variables, and by the installer's tests. No allocation, no `unsafe`.

/// What Toren calls itself in the list.
pub const TOREN: &str = "Toren OS";
/// What Windows calls itself, in every language. Limine looks for the same name (`boot-slots.rs`).
pub const WINDOWS: &str = "Windows Boot Manager";
/// `LOAD_OPTION_ACTIVE`.
const ACTIVE: u32 = 1;
/// The attributes and the length of the path.
const HEAD: usize = 6;

/// One thing the computer can start (`EFI_LOAD_OPTION`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootOption<'a> {
    pub active: bool,
    /// UTF-16LE.
    name: &'a [u8],
    /// The device path, with its end.
    pub path: &'a [u8],
}

impl<'a> BootOption<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<BootOption<'a>> {
        let (head, rest) = bytes.split_first_chunk::<HEAD>()?;
        let attributes = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let length = usize::from(u16::from_le_bytes([head[4], head[5]]));
        let end = 2 * rest.as_chunks::<2>().0.iter().position(|c| *c == [0, 0])?;
        Some(BootOption {
            active: attributes & ACTIVE != 0,
            name: &rest[..end],
            path: rest[end + 2..].get(..length)?,
        })
    }

    pub fn is_named(&self, name: &str) -> bool {
        name.encode_utf16()
            .map(u16::to_le_bytes)
            .eq(self.name.as_chunks::<2>().0.iter().copied())
    }

    /// The bytes of an active option with this name and path, written into `out`.
    pub fn write<'b>(name: &str, path: &[u8], out: &'b mut [u8]) -> Option<&'b [u8]> {
        let length = u16::try_from(path.len()).ok()?;
        let name_bytes = 2 * (name.encode_utf16().count() + 1);
        let total = HEAD + name_bytes + path.len();
        let (head, rest) = out.get_mut(..total)?.split_first_chunk_mut::<HEAD>()?;
        head[..4].copy_from_slice(&ACTIVE.to_le_bytes());
        head[4..].copy_from_slice(&length.to_le_bytes());
        let (text, to) = rest.split_at_mut(name_bytes);
        let units = name.encode_utf16().chain([0]);
        for (to, unit) in text.as_chunks_mut::<2>().0.iter_mut().zip(units) {
            *to = unit.to_le_bytes();
        }
        to.copy_from_slice(path);
        Some(&out[..total])
    }
}

/// Most entries in the order that this handles. No real list comes near it.
pub const ORDER_MAX: usize = 128;

/// `BootOrder`: the numbers of the options, the first one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    bytes: [u8; 2 * ORDER_MAX],
    count: usize,
}

impl Order {
    pub fn parse(bytes: &[u8]) -> Option<Order> {
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let mut order = Order {
            bytes: [0; 2 * ORDER_MAX],
            count: bytes.len() / 2,
        };
        order.bytes.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(order)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..2 * self.count]
    }

    pub fn numbers(&self) -> impl Iterator<Item = u16> {
        self.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
    }

    /// The same with `number` first, and the others after it as they were. `None`: no place left.
    pub fn with_first(&self, number: u16) -> Option<Order> {
        let mut order = Order {
            bytes: [0; 2 * ORDER_MAX],
            count: 0,
        };
        for number in [number]
            .into_iter()
            .chain(self.numbers().filter(|&n| n != number))
        {
            let at = 2 * order.count;
            order
                .bytes
                .get_mut(at..at + 2)?
                .copy_from_slice(&number.to_le_bytes());
            order.count += 1;
        }
        Some(order)
    }
}

/// The name of option `number`'s variable, `Boot` and four hexadecimal digits, and its end.
pub fn variable(number: u16) -> [u16; 9] {
    let digit = |shift: u16| {
        let digit = (number >> shift & 15) as u8;
        u16::from(match digit {
            0..=9 => b'0' + digit,
            _ => b'A' + digit - 10,
        })
    };
    let [b, o, _, t] = b"Boot".map(u16::from);
    [b, o, o, t, digit(12), digit(8), digit(4), digit(0), 0]
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    #[test]
    fn an_option_reads_back() {
        let mut out = [0xaa; 64];
        let bytes = BootOption::write(TOREN, b"path", &mut out).unwrap();
        assert_eq!(bytes[..6], [1, 0, 0, 0, 4, 0]);
        assert_eq!(bytes.len(), 6 + 2 * 9 + 4);
        let option = BootOption::parse(bytes).unwrap();
        assert!(option.active && option.is_named(TOREN));
        assert_eq!(option.path, b"path");
        for other in ["Toren", "Toren OS 2", "toren OS", ""] {
            assert!(!option.is_named(other), "{other}");
        }
        assert_eq!(BootOption::write(TOREN, b"path", &mut [0; 27]), None);
    }

    #[test]
    fn what_windows_writes_is_known() {
        // As Windows does: more data after the path, which is not part of it.
        let mut out = [0; 128];
        let mut bytes = BootOption::write(WINDOWS, &[4, 1, 42, 0], &mut out)
            .unwrap()
            .to_vec();
        bytes.extend(b"WINDOWS\0data");
        let option = BootOption::parse(&bytes).unwrap();
        assert!(option.is_named("Windows Boot Manager"));
        assert_eq!(option.path, [4, 1, 42, 0]);
        bytes[0] = 0;
        assert!(!BootOption::parse(&bytes).unwrap().active);
    }

    #[test]
    fn a_damaged_option_is_nothing() {
        let mut out = [0; 64];
        let bytes = BootOption::write(TOREN, b"path", &mut out).unwrap();
        for length in 0..bytes.len() {
            assert_eq!(BootOption::parse(&bytes[..length]), None, "{length}");
        }
    }

    #[test]
    fn one_goes_first_and_the_others_stay() {
        let order = |numbers: &[u16]| {
            let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
            Order::parse(&bytes).unwrap()
        };
        let with = |numbers: &[u16], first| order(numbers).with_first(first).unwrap();
        assert_eq!(with(&[], 7), order(&[7]));
        assert_eq!(with(&[1, 0x1234], 7), order(&[7, 1, 0x1234]));
        assert_eq!(with(&[1, 7, 2], 7), order(&[7, 1, 2]));
        assert_eq!(with(&[7, 1], 7), order(&[7, 1]));
        let full: Vec<u16> = (0..128).collect();
        assert_eq!(order(&full).with_first(200), None);
        assert_eq!(with(&full, 127).numbers().count(), 128);
        assert_eq!(Order::parse(&[1]), None);
        assert_eq!(Order::parse(&[0; 258]), None);
    }

    #[test]
    fn variables_have_four_capital_digits() {
        let name = |n| std::string::String::from_utf16(&variable(n)).unwrap();
        assert_eq!(name(0), "Boot0000\0");
        assert_eq!(name(0x2A0F), "Boot2A0F\0");
    }
}

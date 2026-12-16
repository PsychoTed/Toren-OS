// SPDX-License-Identifier: MIT OR Apache-2.0
//! HID report descriptors (HID 1.11, 6.2.2): finds the keyboard input
//! report of a device that has no boot-protocol keyboard interface, such
//! as the Surface Touch Cover 2 (045e:07a7). Only the common layout is
//! accepted: a modifier bitfield (usages E0..E7, one bit each) and a byte
//! array of key usages, both on page 7 inside a Generic Desktop Keyboard
//! application collection. Every read is bounds-checked; a truncated or
//! malformed descriptor yields `None`, never a partial layout.

use crate::hid::KeyboardReport;

/// The largest report the driver extracts keys from (full-speed packet).
pub const MAX_REPORT_BYTES: usize = 64;
const MAX_REPORT_IDS: usize = 16;
const MAX_PUSH: usize = 4;
const MAX_LOCAL_USAGES: usize = 8;
const KEYBOARD_PAGE: u16 = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyboardLayout {
    /// The report ID byte that prefixes the report, if the device uses IDs.
    pub id: Option<u8>,
    /// Bit offset of the eight modifier bits (E0..E7), after the ID byte.
    pub modifiers: Option<u32>,
    /// Bit offset of the first key usage byte, after the ID byte.
    pub keys: u32,
    /// Key usage bytes in the array, at most 6 are read.
    pub key_count: u8,
    /// Report length in bytes, including the ID byte.
    pub bytes: u16,
}

#[derive(Clone, Copy, Default)]
struct Global {
    page: u16,
    size: u32,
    count: u32,
    id: u8,
}

#[derive(Clone, Copy)]
struct Local {
    usages: [u32; MAX_LOCAL_USAGES],
    used: usize,
    min: Option<u32>,
    max: Option<u32>,
}

impl Local {
    const EMPTY: Self = Self {
        usages: [0; MAX_LOCAL_USAGES],
        used: 0,
        min: None,
        max: None,
    };

    /// The extended usage (page << 16 | id) of a local item value.
    fn extended(value: u32, size: usize, page: u16) -> u32 {
        if size == 4 {
            value
        } else {
            (u32::from(page) << 16) | (value & 0xffff)
        }
    }
}

#[derive(Clone, Copy)]
struct Found {
    id: u8,
    modifiers: Option<u32>,
    keys: Option<(u32, u8)>,
}

/// Input bits per report ID, to know each item's offset in its report.
struct Offsets {
    ids: [(u8, u32); MAX_REPORT_IDS],
    used: usize,
}

impl Offsets {
    fn bits(&mut self, id: u8) -> Option<&mut u32> {
        let position = match self.ids[..self.used].iter().position(|entry| entry.0 == id) {
            Some(position) => position,
            None => {
                let slot = self.ids.get_mut(self.used)?;
                *slot = (id, 0);
                self.used += 1;
                self.used - 1
            }
        };
        Some(&mut self.ids[position].1)
    }

    fn get(&self, id: u8) -> u32 {
        self.ids[..self.used]
            .iter()
            .find(|entry| entry.0 == id)
            .map_or(0, |entry| entry.1)
    }
}

fn value(data: &[u8]) -> u32 {
    data.iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | u32::from(*byte))
}

/// The first keyboard input report layout in a report descriptor.
pub fn keyboard_layout(descriptor: &[u8]) -> Option<KeyboardLayout> {
    let mut global = Global::default();
    let mut stack = [Global::default(); MAX_PUSH];
    let mut pushed = 0;
    let mut local = Local::EMPTY;
    let mut offsets = Offsets {
        ids: [(0, 0); MAX_REPORT_IDS],
        used: 0,
    };
    let mut depth = 0u32;
    let mut keyboard_collection = false;
    let mut any_id = false;
    let mut found: Option<Found> = None;
    let mut rest = descriptor;

    while let Some(&prefix) = rest.first() {
        if prefix == 0xfe {
            // Long item: no defined long items exist; skip it whole.
            let size = usize::from(*rest.get(1)?);
            rest = rest.get(3 + size..)?;
            continue;
        }
        let size = match prefix & 3 {
            3 => 4,
            size => usize::from(size),
        };
        let data = rest.get(1..1 + size)?;
        rest = &rest[1 + size..];
        let data_value = value(data);
        let tag = prefix >> 4;
        match (prefix >> 2) & 3 {
            // Main items.
            0 => {
                match tag {
                    0x8 => {
                        let bits = *offsets.bits(global.id)?;
                        let total = global.size.checked_mul(global.count)?;
                        let constant = data_value & 1 != 0;
                        let variable = data_value & 2 != 0;
                        if keyboard_collection && !constant && global.page == KEYBOARD_PAGE {
                            let entry = found.get_or_insert(Found {
                                id: global.id,
                                modifiers: None,
                                keys: None,
                            });
                            if entry.id == global.id {
                                let modifier_range = local.min
                                    == Some(u32::from(KEYBOARD_PAGE) << 16 | 0xe0)
                                    && local.max == Some(u32::from(KEYBOARD_PAGE) << 16 | 0xe7);
                                if variable
                                    && global.size == 1
                                    && global.count == 8
                                    && modifier_range
                                    && entry.modifiers.is_none()
                                {
                                    entry.modifiers = Some(bits);
                                } else if !variable
                                    && global.size == 8
                                    && global.count >= 1
                                    && entry.keys.is_none()
                                {
                                    entry.keys = Some((bits, global.count.min(6) as u8));
                                }
                            }
                        }
                        *offsets.bits(global.id)? = bits.checked_add(total)?;
                    }
                    0xa => {
                        depth = depth.checked_add(1)?;
                        // Application collection at top level.
                        if depth == 1 && data_value == 1 {
                            let usage = local.usages[..local.used].first().copied();
                            keyboard_collection = usage == Some(0x0001_0006);
                        }
                    }
                    0xc => {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 {
                            keyboard_collection = false;
                        }
                    }
                    0x9 | 0xb => {}
                    _ => return None,
                }
                local = Local::EMPTY;
            }
            // Global items.
            1 => match tag {
                0x0 => global.page = u16::try_from(data_value).ok()?,
                0x7 => global.size = data_value,
                0x8 => {
                    global.id = u8::try_from(data_value).ok().filter(|id| *id != 0)?;
                    any_id = true;
                }
                0x9 => global.count = data_value,
                0xa => {
                    *stack.get_mut(pushed)? = global;
                    pushed += 1;
                }
                0xb => {
                    pushed = pushed.checked_sub(1)?;
                    global = stack[pushed];
                }
                _ => {}
            },
            // Local items.
            2 => {
                let usage = Local::extended(data_value, size, global.page);
                match tag {
                    0x0 => {
                        if let Some(slot) = local.usages.get_mut(local.used) {
                            *slot = usage;
                            local.used += 1;
                        }
                    }
                    0x1 => local.min = Some(usage),
                    0x2 => local.max = Some(usage),
                    _ => {}
                }
            }
            _ => return None,
        }
    }
    let found = found?;
    let (keys, key_count) = found.keys?;
    let id = any_id.then_some(found.id);
    let bits = offsets.get(found.id);
    let bytes = bits.div_ceil(8) + u32::from(id.is_some());
    let bytes = u16::try_from(bytes)
        .ok()
        .filter(|bytes| usize::from(*bytes) <= MAX_REPORT_BYTES)?;
    // Key bytes must be byte aligned so the array reads like a boot report.
    (keys % 8 == 0).then_some(KeyboardLayout {
        id,
        modifiers: found.modifiers,
        keys,
        key_count,
        bytes,
    })
}

fn bits_at(report: &[u8], offset: u32, width: u32) -> Option<u8> {
    let mut out = 0u8;
    for bit in 0..width {
        let at = offset.checked_add(bit)?;
        let byte = *report.get(usize::try_from(at / 8).ok()?)?;
        out |= ((byte >> (at % 8)) & 1) << bit;
    }
    Some(out)
}

impl KeyboardLayout {
    /// The keyboard state in one received report. `None` for a report of
    /// another ID (a touchpad or consumer key on the same endpoint), a
    /// short report, or the HID error usages (ErrorRollOver etc.).
    pub fn extract(&self, report: &[u8]) -> Option<KeyboardReport> {
        let body = match self.id {
            Some(id) => report.split_first().filter(|(first, _)| **first == id)?.1,
            None => report,
        };
        if report.len() < usize::from(self.bytes) {
            return None;
        }
        let modifiers = match self.modifiers {
            Some(offset) => bits_at(body, offset, 8)?,
            None => 0,
        };
        let mut keys = [0; 6];
        for (index, key) in keys
            .iter_mut()
            .take(usize::from(self.key_count))
            .enumerate()
        {
            *key = bits_at(body, self.keys + index as u32 * 8, 8)?;
        }
        crate::hid::keyboard_report([
            modifiers, 0, keys[0], keys[1], keys[2], keys[3], keys[4], keys[5],
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The HID 1.11 Appendix B.1 boot keyboard descriptor.
    const BOOT: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25,
        0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05,
        0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91,
        0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
        0x81, 0x00, 0xc0,
    ];

    /// A composite like the Surface covers: a touchpad collection with
    /// report ID 2 first, then the keyboard as report ID 1, then a
    /// consumer-control collection (ID 3).
    fn composite() -> Vec<u8> {
        let mut d = vec![
            // Mouse/touchpad, ID 2: 3 buttons + 5 pad bits + X + Y.
            0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x02, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09,
            0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02,
            0x95, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f,
            0x75, 0x08, 0x95, 0x02, 0x81, 0x06, 0xc0, 0xc0,
        ];
        // Keyboard, ID 1, built from the boot descriptor with an ID item
        // after the collection start.
        d.extend_from_slice(&BOOT[..6]);
        d.extend_from_slice(&[0x85, 0x01]);
        d.extend_from_slice(&BOOT[6..]);
        d.extend_from_slice(&[
            // Consumer control, ID 3, one 16-bit usage.
            0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x03, 0x15, 0x00, 0x26, 0xff, 0x03, 0x19,
            0x00, 0x2a, 0xff, 0x03, 0x75, 0x10, 0x95, 0x01, 0x81, 0x00, 0xc0,
        ]);
        d
    }

    #[test]
    fn boot_descriptor_matches_boot_report_layout() {
        let layout = keyboard_layout(BOOT).unwrap();
        assert_eq!(
            layout,
            KeyboardLayout {
                id: None,
                modifiers: Some(0),
                keys: 16,
                key_count: 6,
                bytes: 8,
            }
        );
        let report = layout.extract(&[0x02, 0, 0x04, 0x05, 0, 0, 0, 0]).unwrap();
        assert_eq!(report.modifiers, 2);
        assert_eq!(report.keys, [4, 5, 0, 0, 0, 0]);
        assert_eq!(layout.extract(&[0x02, 0, 0x04]), None);
        assert_eq!(layout.extract(&[0, 0, 1, 1, 1, 1, 1, 1]), None);
    }

    #[test]
    fn keyboard_in_composite_uses_its_report_id() {
        let layout = keyboard_layout(&composite()).unwrap();
        assert_eq!(layout.id, Some(1));
        assert_eq!(layout.modifiers, Some(0));
        assert_eq!(layout.keys, 16);
        assert_eq!(layout.bytes, 9);
        let report = layout.extract(&[1, 0x20, 0, 0x2f, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(report.modifiers, 0x20);
        assert_eq!(report.keys[0], 0x2f);
        // Touchpad and consumer reports on the same endpoint are ignored.
        assert_eq!(layout.extract(&[2, 1, 5, 0xfb]), None);
        assert_eq!(layout.extract(&[3, 0xe9, 0]), None);
        // A keyboard report cut short is rejected, not read past its end.
        assert_eq!(layout.extract(&[1, 0, 0, 4]), None);
    }

    #[test]
    fn non_keyboard_descriptors_have_no_layout() {
        let d = composite();
        // Touchpad only (first collection).
        assert_eq!(keyboard_layout(&d[..50]), None);
        // Generic Desktop Mouse usage in place of Keyboard.
        let mut mouse = BOOT.to_vec();
        mouse[3] = 0x02;
        assert_eq!(keyboard_layout(&mouse), None);
    }

    #[test]
    fn truncated_and_malformed_descriptors_are_rejected() {
        for cut in 0..BOOT.len() {
            // Never panics; a prefix may only lack the key array.
            let layout = keyboard_layout(&BOOT[..cut]);
            assert!(
                layout.is_none() || cut >= 61,
                "prefix {cut} gave {layout:?}"
            );
        }
        let mut bad = BOOT.to_vec();
        bad.push(0xc0); // End Collection below depth 0.
        assert_eq!(keyboard_layout(&bad), None);
        let mut bad = BOOT.to_vec();
        bad.insert(0, 0x85);
        bad.insert(1, 0x00); // Report ID 0 is reserved.
        assert_eq!(keyboard_layout(&bad), None);
        // Long item with a length past the end.
        assert_eq!(keyboard_layout(&[0xfe, 0x40, 0x00]), None);
        // Huge Report Size * Count overflows the bit offset.
        let mut bad = BOOT.to_vec();
        bad.splice(0..0, [0x75, 0xff, 0x97, 0xff, 0xff, 0xff, 0xff, 0x81, 0x00]);
        assert_eq!(keyboard_layout(&bad), None);
    }

    #[test]
    fn oversized_or_unaligned_key_arrays_are_rejected() {
        // A 64-byte vendor input before the keys makes the report too long.
        let mut long = BOOT[..6].to_vec();
        long.extend_from_slice(&[0x06, 0x00, 0xff, 0x75, 0x08, 0x95, 0x40, 0x81, 0x02]);
        long.extend_from_slice(&BOOT[6..]);
        assert_eq!(keyboard_layout(&long), None);
        // A 4-bit pad shifts the key array off a byte boundary.
        let mut unaligned = BOOT.to_vec();
        unaligned.splice(
            22..22,
            [0x75, 0x04, 0x95, 0x01, 0x81, 0x01, 0x75, 0x01, 0x95, 0x08],
        );
        assert_eq!(keyboard_layout(&unaligned), None);
    }

    #[test]
    fn deterministic_fuzz_never_panics() {
        let mut state = 0x1234_5678u32;
        let base = composite();
        for _ in 0..20_000 {
            let mut d = base.clone();
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let index = state as usize % d.len();
                d[index] = (state >> 8) as u8;
            }
            let cut = (state >> 16) as usize % (d.len() + 1);
            if let Some(layout) = keyboard_layout(&d[..cut]) {
                assert!(usize::from(layout.bytes) <= MAX_REPORT_BYTES);
                let report = [0x5a; MAX_REPORT_BYTES];
                let _ = layout.extract(&report[..usize::from(layout.bytes)]);
            }
        }
    }
}

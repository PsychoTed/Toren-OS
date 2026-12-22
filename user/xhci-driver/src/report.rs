// SPDX-License-Identifier: MIT OR Apache-2.0
//! HID report descriptors (HID 1.11, 6.2.2): finds the keyboard and
//! relative-mouse input reports of a device that has no boot-protocol
//! interface, such as the Surface Touch Cover 2 (045e:07a7).
//!
//! Keyboard: a modifier bitfield (usages E0..E7, one bit each) and a byte
//! array of key usages, both on page 7 inside a Generic Desktop Keyboard
//! application collection. Mouse: buttons 1..3 (page 9, one bit each) and
//! relative X/Y (optionally wheel) inside a Generic Desktop Mouse
//! application collection; touchpads report through such a collection
//! until the host switches them to multi-touch mode, which this driver
//! never does. Every read is bounds-checked; a truncated or malformed
//! descriptor yields `None`, never a partial layout.

use crate::hid::{KeyboardReport, MouseReport};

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

/// A relative mouse input report: (bit offset, bit size) per field,
/// offsets after the ID byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MouseLayout {
    pub id: Option<u8>,
    pub buttons: [Option<u32>; 3],
    pub x: (u32, u8),
    pub y: (u32, u8),
    pub wheel: Option<(u32, u8)>,
    /// Report length in bytes, including the ID byte.
    pub bytes: u16,
}

pub const MAX_APPLICATIONS: usize = 8;
/// Top-level application collections this driver decodes (usage page << 16 | usage).
pub const KEYBOARD: u32 = 0x0001_0006;
pub const MOUSE: u32 = 0x0001_0002;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Layouts {
    pub keyboard: Option<KeyboardLayout>,
    pub mouse: Option<MouseLayout>,
    /// Diagnostics: top-level application collections in order, as
    /// (usage page << 16 | usage, first report ID inside, 0 = none).
    pub applications: [Option<(u32, u8)>; MAX_APPLICATIONS],
}

impl Layouts {
    /// Whether any input is decoded with these layouts (report protocol).
    pub fn active(&self) -> bool {
        self.keyboard.is_some() || self.mouse.is_some()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Application {
    Other,
    Keyboard,
    Mouse,
}

#[derive(Clone, Copy)]
struct MouseFound {
    id: u8,
    buttons: [Option<u32>; 3],
    x: Option<(u32, u8)>,
    y: Option<(u32, u8)>,
    wheel: Option<(u32, u8)>,
}

const MOUSE_FIELDS: u32 = 64;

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

    /// The usage of field `index` of a main item (HID 1.11, 6.2.2.8: the
    /// last usage repeats for the remaining fields).
    fn usage_at(&self, index: u32) -> Option<u32> {
        if let Some(&usage) = self.usages[..self.used].get(index as usize) {
            return Some(usage);
        }
        if let (Some(min), Some(max)) = (self.min, self.max) {
            return min
                .checked_add(index)
                .filter(|usage| *usage <= max)
                .or(Some(max));
        }
        self.usages[..self.used].last().copied()
    }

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
#[cfg(test)]
pub fn keyboard_layout(descriptor: &[u8]) -> Option<KeyboardLayout> {
    layouts(descriptor)?.keyboard
}

/// The first keyboard and relative-mouse input layouts in a report
/// descriptor; `None` if the descriptor is malformed.
pub fn layouts(descriptor: &[u8]) -> Option<Layouts> {
    let mut global = Global::default();
    let mut stack = [Global::default(); MAX_PUSH];
    let mut pushed = 0;
    let mut local = Local::EMPTY;
    let mut offsets = Offsets {
        ids: [(0, 0); MAX_REPORT_IDS],
        used: 0,
    };
    let mut depth = 0u32;
    let mut application = Application::Other;
    let mut applications = [None; MAX_APPLICATIONS];
    let mut current_application: Option<usize> = None;
    let mut any_id = false;
    let mut found: Option<Found> = None;
    let mut mouse: Option<MouseFound> = None;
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
                        let relative = data_value & 4 != 0;
                        if application == Application::Mouse && !constant && variable {
                            let entry = mouse.get_or_insert(MouseFound {
                                id: global.id,
                                buttons: [None; 3],
                                x: None,
                                y: None,
                                wheel: None,
                            });
                            if entry.id == global.id {
                                for index in 0..global.count.min(MOUSE_FIELDS) {
                                    let at = bits.checked_add(global.size.checked_mul(index)?)?;
                                    let field = Some((at, global.size as u8));
                                    let sized = (2..=16).contains(&global.size) && relative;
                                    match local.usage_at(index) {
                                        Some(usage @ 0x0009_0001..=0x0009_0003)
                                            if global.size == 1 =>
                                        {
                                            let slot = &mut entry.buttons[(usage & 3) as usize - 1];
                                            slot.get_or_insert(at);
                                        }
                                        Some(0x0001_0030) if sized && entry.x.is_none() => {
                                            entry.x = field
                                        }
                                        Some(0x0001_0031) if sized && entry.y.is_none() => {
                                            entry.y = field
                                        }
                                        Some(0x0001_0038) if sized && entry.wheel.is_none() => {
                                            entry.wheel = field
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        if application == Application::Keyboard
                            && !constant
                            && global.page == KEYBOARD_PAGE
                        {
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
                            current_application = applications.iter().position(Option::is_none);
                            if let Some(index) = current_application {
                                applications[index] = Some((usage.unwrap_or(0), 0));
                            }
                            application = match local.usages[..local.used].first() {
                                Some(&KEYBOARD) => Application::Keyboard,
                                Some(&MOUSE) => Application::Mouse,
                                _ => Application::Other,
                            };
                        }
                    }
                    0xc => {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 {
                            application = Application::Other;
                            current_application = None;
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
                    if let Some(Some((_, id @ 0))) =
                        current_application.map(|index| &mut applications[index])
                    {
                        *id = global.id;
                    }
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
    let report_bytes = |id: u8| {
        let bytes = offsets.get(id).div_ceil(8) + u32::from(any_id);
        u16::try_from(bytes)
            .ok()
            .filter(|bytes| usize::from(*bytes) <= MAX_REPORT_BYTES)
    };
    let keyboard = found.and_then(|found| {
        let (keys, key_count) = found.keys?;
        // Key bytes must be byte aligned so the array reads like a boot report.
        (keys % 8 == 0).then_some(())?;
        Some(KeyboardLayout {
            id: any_id.then_some(found.id),
            modifiers: found.modifiers,
            keys,
            key_count,
            bytes: report_bytes(found.id)?,
        })
    });
    let mouse = mouse.and_then(|found| {
        Some(MouseLayout {
            id: any_id.then_some(found.id),
            buttons: found.buttons,
            x: found.x?,
            y: found.y?,
            wheel: found.wheel,
            bytes: report_bytes(found.id)?,
        })
    });
    Some(Layouts {
        keyboard,
        mouse,
        applications,
    })
}

fn bits_at(report: &[u8], offset: u32, width: u32) -> Option<u32> {
    if width > 16 {
        return None;
    }
    let mut out = 0u32;
    for bit in 0..width {
        let at = offset.checked_add(bit)?;
        let byte = *report.get(usize::try_from(at / 8).ok()?)?;
        out |= u32::from((byte >> (at % 8)) & 1) << bit;
    }
    Some(out)
}

/// A two's-complement field of `width` bits (2..=16), sign-extended.
fn signed_at(report: &[u8], (offset, width): (u32, u8)) -> Option<i32> {
    let width = u32::from(width);
    let raw = bits_at(report, offset, width)?;
    let shift = 32 - width;
    Some(((raw << shift) as i32) >> shift)
}

/// The body after a matching report ID byte, if the report is long enough.
fn body(report: &[u8], id: Option<u8>, bytes: u16) -> Option<&[u8]> {
    if report.len() < usize::from(bytes) {
        return None;
    }
    match id {
        Some(id) => report
            .split_first()
            .filter(|(first, _)| **first == id)
            .map(|r| r.1),
        None => Some(report),
    }
}

impl MouseLayout {
    /// Buttons, motion clamped to the boot report range, and wheel.
    /// `None` for a report of another ID or a short report.
    pub fn extract(&self, report: &[u8]) -> Option<(MouseReport, i8)> {
        let body = body(report, self.id, self.bytes)?;
        let mut buttons = 0;
        for (index, offset) in self.buttons.iter().enumerate() {
            if let Some(offset) = offset {
                buttons |= (bits_at(body, *offset, 1)? as u8) << index;
            }
        }
        let clamp = |value: i32| value.clamp(-127, 127) as i8;
        let wheel = match self.wheel {
            Some(field) => clamp(signed_at(body, field)?),
            None => 0,
        };
        Some((
            MouseReport {
                buttons,
                x: clamp(signed_at(body, self.x)?),
                y: clamp(signed_at(body, self.y)?),
            },
            wheel,
        ))
    }
}

impl KeyboardLayout {
    /// The keyboard state in one received report. `None` for a report of
    /// another ID (a touchpad or consumer key on the same endpoint), a
    /// short report, or the HID error usages (ErrorRollOver etc.).
    pub fn extract(&self, report: &[u8]) -> Option<KeyboardReport> {
        let body = body(report, self.id, self.bytes)?;
        let modifiers = match self.modifiers {
            Some(offset) => bits_at(body, offset, 8)? as u8,
            None => 0,
        };
        let mut keys = [0; 6];
        for (index, key) in keys
            .iter_mut()
            .take(usize::from(self.key_count))
            .enumerate()
        {
            *key = bits_at(body, self.keys + index as u32 * 8, 8)? as u8;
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
    fn relative_mouse_in_composite_is_found_next_to_the_keyboard() {
        let layouts = layouts(&composite()).unwrap();
        assert_eq!(layouts.keyboard.unwrap().id, Some(1));
        let mouse = layouts.mouse.unwrap();
        assert_eq!(
            mouse,
            MouseLayout {
                id: Some(2),
                buttons: [Some(0), Some(1), Some(2)],
                x: (8, 8),
                y: (16, 8),
                wheel: None,
                bytes: 4,
            }
        );
        let (report, wheel) = mouse.extract(&[2, 0b101, 0xfb, 0x03]).unwrap();
        assert_eq!(
            (report.buttons, report.x, report.y, wheel),
            (0b101, -5, 3, 0)
        );
        // Keyboard and consumer reports are not mouse reports, and the
        // keyboard layout does not take mouse reports.
        assert_eq!(mouse.extract(&[1, 0, 0, 4, 0, 0, 0, 0, 0]), None);
        assert_eq!(mouse.extract(&[3, 0xe9, 0]), None);
        assert_eq!(layouts.keyboard.unwrap().extract(&[2, 1, 5, 0xfb]), None);
        assert_eq!(mouse.extract(&[2, 1, 5]), None);
    }

    /// A touchpad mouse collection like precision touchpads expose before
    /// multi-touch mode: 2 buttons, 6 pad bits, 16-bit relative X/Y and
    /// an 8-bit wheel, no report IDs.
    const TOUCHPAD_MOUSE: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x02, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x81, 0x02, 0x95, 0x06, 0x81, 0x03,
        0x05, 0x01, 0x16, 0x01, 0x80, 0x26, 0xff, 0x7f, 0x75, 0x10, 0x95, 0x02, 0x09, 0x30, 0x09,
        0x31, 0x81, 0x06, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x01, 0x09, 0x38, 0x81, 0x06,
        0xc0, 0xc0,
    ];

    #[test]
    fn wide_relative_axes_are_sign_extended_and_clamped() {
        let mouse = layouts(TOUCHPAD_MOUSE).unwrap().mouse.unwrap();
        assert_eq!(mouse.buttons, [Some(0), Some(1), None]);
        assert_eq!(
            (mouse.x, mouse.y, mouse.wheel),
            ((8, 16), (24, 16), Some((40, 8)))
        );
        assert_eq!(mouse.bytes, 6);
        // X = +300 (clamped), Y = -2, wheel = -1.
        let (report, wheel) = mouse
            .extract(&[0b10, 0x2c, 0x01, 0xfe, 0xff, 0xff])
            .unwrap();
        assert_eq!(
            (report.buttons, report.x, report.y, wheel),
            (0b10, 127, -2, -1)
        );
        // Absolute axes (a digitizer-style pointer) are not a relative mouse.
        let mut absolute = TOUCHPAD_MOUSE.to_vec();
        absolute[47] = 0x02;
        assert_eq!(layouts(&absolute).unwrap().mouse, None);
        // A mouse without Y is not usable.
        let mut no_y = TOUCHPAD_MOUSE.to_vec();
        no_y[45] = 0x30;
        assert_eq!(layouts(&no_y).unwrap().mouse, None);
    }

    #[test]
    fn application_collections_are_listed_with_their_report_ids() {
        let found = layouts(&composite()).unwrap();
        assert_eq!(
            found.applications[..4],
            [
                Some((0x0001_0002, 2)),
                Some((0x0001_0006, 1)),
                Some((0x000c_0001, 3)),
                None
            ]
        );
        assert_eq!(
            layouts(BOOT).unwrap().applications[0],
            Some((0x0001_0006, 0))
        );
        assert!(layouts(BOOT).unwrap().active());
        assert!(!layouts(&composite()[..0]).unwrap().active());
    }

    #[test]
    fn deterministic_fuzz_never_panics() {
        let mut state = 0x1234_5678u32;
        let base = composite();
        for round in 0..40_000 {
            let mut d = if round % 2 == 0 {
                base.clone()
            } else {
                TOUCHPAD_MOUSE.to_vec()
            };
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let index = state as usize % d.len();
                d[index] = (state >> 8) as u8;
            }
            let cut = (state >> 16) as usize % (d.len() + 1);
            let report = [0x5a; MAX_REPORT_BYTES];
            let found = layouts(&d[..cut]).unwrap_or_default();
            if let Some(layout) = found.keyboard {
                assert!(usize::from(layout.bytes) <= MAX_REPORT_BYTES);
                let _ = layout.extract(&report[..usize::from(layout.bytes)]);
            }
            if let Some(layout) = found.mouse {
                assert!(usize::from(layout.bytes) <= MAX_REPORT_BYTES);
                let _ = layout.extract(&report[..usize::from(layout.bytes)]);
                let _ = layout.extract(&report);
            }
        }
    }
}

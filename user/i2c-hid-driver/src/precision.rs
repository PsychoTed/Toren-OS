// SPDX-License-Identifier: MIT OR Apache-2.0
//! Precision touchpads (Microsoft, "Windows Precision Touchpad" collections): finds where in its reports a touchpad says
//! where each finger is, and the setting that makes it send such reports instead of a mouse's. Pure: everything comes from
//! the device's report descriptor and reports, and every read is checked. Sizes are in micrometres, so that what is built
//! on top fits every pad.

/// Fingers that are followed at the same time. Windows asks for at least three and at most five.
pub const MAX_CONTACTS: usize = 5;
/// The largest feature report that is written, the ID included.
pub const MAX_FEATURE: usize = 32;
const MAX_IDS: usize = 16;
const MAX_PUSH: usize = 4;
const MAX_USAGES: usize = 8;

const TOUCHPAD: u32 = 0x000d_0005;
const CONFIGURATION: u32 = 0x000d_000e;
const FINGER: u32 = 0x000d_0022;
const X: u32 = 0x0001_0030;
const Y: u32 = 0x0001_0031;
const TIP: u32 = 0x000d_0042;
const CONFIDENCE: u32 = 0x000d_0047;
const CONTACT_ID: u32 = 0x000d_0051;
const CONTACT_COUNT: u32 = 0x000d_0054;
const INPUT_MODE: u32 = 0x000d_0052;
const SURFACE_SWITCH: u32 = 0x000d_0057;
const BUTTON_SWITCH: u32 = 0x000d_0058;
const BUTTON: u32 = 0x0009_0001;
/// The Input Mode that gives finger reports (0 is the mouse).
const MODE_TOUCHPAD: u32 = 3;

/// A field of a report: its first bit, after the ID byte, and its width.
type Field = (u32, u8);

/// An axis: its field, the lowest value, how many values, and the micrometres they span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Axis {
    field: Field,
    low: i32,
    span: u32,
    size: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Slot {
    tip: Option<Field>,
    confidence: Option<Field>,
    id: Option<Field>,
    x: Option<Axis>,
    y: Option<Axis>,
}

/// A feature report with settings: its ID, its length without the ID, and what to write where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub id: u8,
    bytes: usize,
    values: [Option<(Field, u32)>; 3],
}

impl Setting {
    /// The report's data, without the ID, in `out`.
    pub fn data<'a>(&self, out: &'a mut [u8; MAX_FEATURE]) -> &'a [u8] {
        out.fill(0);
        for ((at, width), value) in self.values.iter().flatten() {
            for bit in 0..u32::from(*width).min(32) {
                if value >> bit & 1 != 0
                    && let Some(byte) = out.get_mut(((at + bit) / 8) as usize)
                {
                    *byte |= 1 << ((at + bit) % 8);
                }
            }
        }
        &out[..self.bytes.min(MAX_FEATURE)]
    }
}

/// Where a touchpad's report has its fingers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The report's ID; 0 if the device has none.
    pub id: u8,
    slots: [Slot; MAX_CONTACTS],
    used: usize,
    count: Field,
    button: Option<Field>,
    /// The pad's size in micrometres.
    pub width: u32,
    pub height: u32,
    /// The feature reports that turn finger reports on, the one that decides first.
    pub settings: [Option<Setting>; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contact {
    pub id: u32,
    /// Micrometres from the left and the upper edge.
    pub x: i32,
    pub y: i32,
    pub touching: bool,
    /// The device takes it for a finger, and not for a palm.
    pub confident: bool,
}

/// All fingers at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    contacts: [Contact; MAX_CONTACTS],
    used: usize,
    pub button: bool,
}

impl Frame {
    pub fn contacts(&self) -> &[Contact] {
        &self.contacts[..self.used]
    }

    #[cfg(test)]
    pub fn of(contacts: &[Contact], button: bool) -> Self {
        let mut frame = Frame {
            used: contacts.len(),
            button,
            ..Frame::default()
        };
        frame.contacts[..contacts.len()].copy_from_slice(contacts);
        frame
    }
}

/// Puts a frame together. A device whose report has room for fewer fingers than touch it sends several for one moment: the
/// first says how many fingers there are, and the rest say 0.
#[derive(Default)]
pub struct Frames {
    frame: Frame,
    missing: usize,
}

impl Frames {
    /// The fingers after this report. `None`: another report, or more of the same moment follows.
    pub fn report(&mut self, layout: &Layout, report: &[u8]) -> Option<Frame> {
        let body = match layout.id {
            0 => report,
            id => report.split_first().filter(|(first, _)| **first == id)?.1,
        };
        let count = bits(body, layout.count)? as usize;
        if count > 0 || self.missing == 0 {
            self.frame = Frame::default();
            self.missing = count.min(MAX_CONTACTS);
        }
        self.frame.button = match layout.button {
            Some(field) => bits(body, field)? != 0,
            None => false,
        };
        let here = self.missing.min(layout.used);
        for slot in &layout.slots[..here] {
            let (x, y) = (slot.x?, slot.y?);
            let contact = Contact {
                id: bits(body, slot.id?)?,
                x: x.place(body)?,
                y: y.place(body)?,
                touching: bits(body, slot.tip?)? != 0,
                confident: match slot.confidence {
                    Some(field) => bits(body, field)? != 0,
                    None => true,
                },
            };
            if let Some(free) = self.frame.contacts.get_mut(self.frame.used) {
                *free = contact;
                self.frame.used += 1;
            }
        }
        self.missing -= here;
        (self.missing == 0).then_some(self.frame)
    }
}

impl Axis {
    fn place(&self, body: &[u8]) -> Option<i32> {
        let raw = i64::from(bits(body, self.field)?) - i64::from(self.low);
        let raw = raw.clamp(0, i64::from(self.span));
        i32::try_from(raw * i64::from(self.size) / i64::from(self.span)).ok()
    }
}

/// An unsigned field; `None` outside the report or wider than 32 bits.
fn bits(body: &[u8], (at, width): Field) -> Option<u32> {
    let mut value = 0u32;
    for bit in 0..u32::from(width) {
        let at = at.checked_add(bit)?;
        let byte = *body.get((at / 8) as usize)?;
        value |= u32::from(byte >> (at % 8) & 1).checked_shl(bit)?;
    }
    Some(value)
}

#[derive(Clone, Copy, Default)]
struct Global {
    page: u32,
    size: u32,
    count: u32,
    id: u8,
    low: i32,
    high: i64,
    physical_low: i32,
    physical_high: i32,
    exponent: u32,
    unit: u32,
}

impl Global {
    /// The axis that an item with this state is. `None` without a size in centimetres or inches, which a precision touchpad
    /// has to tell.
    fn axis(&self, field: Field) -> Option<Axis> {
        let unit: u64 = match self.unit & 0xff {
            0x11 => 10_000, // centimetres, in micrometres
            0x13 => 25_400, // inches
            _ => return None,
        };
        let span = u32::try_from(self.high - i64::from(self.low)).ok()?;
        let length =
            u64::try_from(i64::from(self.physical_high) - i64::from(self.physical_low)).ok()?;
        // Four bits, two's complement.
        let size = match self.exponent & 15 {
            up @ 0..=7 => length.checked_mul(unit)?.checked_mul(10u64.pow(up))?,
            down => length.checked_mul(unit)? / 10u64.pow(16 - down),
        };
        // From a centimetre to half a metre: anything else is a mistake in the descriptor.
        let size = u32::try_from(size)
            .ok()
            .filter(|s| (10_000..=500_000).contains(s))?;
        (span > 0).then_some(Axis {
            field,
            low: self.low,
            span,
            size,
        })
    }
}

/// The bits so far in each report, by its ID.
#[derive(Default)]
struct Lengths([(u8, u32); MAX_IDS], usize);

impl Lengths {
    fn of(&mut self, id: u8) -> Option<&mut u32> {
        let at = match self.0[..self.1].iter().position(|(known, _)| *known == id) {
            Some(at) => at,
            None => {
                *self.0.get_mut(self.1)? = (id, 0);
                self.1 += 1;
                self.1 - 1
            }
        };
        Some(&mut self.0[at].1)
    }
}

/// The precision touchpad in a report descriptor. `None`: there is none, or it does not say what is needed to use it.
pub fn layout(descriptor: &[u8]) -> Option<Layout> {
    let mut global = Global::default();
    let (mut stack, mut pushed) = ([Global::default(); MAX_PUSH], 0);
    let (mut usages, mut named) = ([0u32; MAX_USAGES], 0);
    let (mut lowest, mut highest) = (None, None);
    let (mut inputs, mut features) = (Lengths::default(), Lengths::default());
    let (mut depth, mut application) = (0u32, 0u32);
    let (mut slots, mut used) = ([Slot::default(); MAX_CONTACTS], 0);
    let mut in_finger = None;
    let (mut id, mut count, mut button) = (None, None, None);
    let (mut mode, mut surface, mut switch) = (None, None, None);
    let mut rest = descriptor;
    while let Some(&prefix) = rest.first() {
        if prefix == 0xfe {
            let size = usize::from(*rest.get(1)?);
            rest = rest.get(3 + size..)?;
            continue;
        }
        let size = [0, 1, 2, 4][usize::from(prefix & 3)];
        let data = rest.get(1..1 + size)?;
        rest = &rest[1 + size..];
        let value = data
            .iter()
            .rev()
            .fold(0, |v, byte| v << 8 | u32::from(*byte));
        // The same with a sign.
        let signed = match size {
            1 => i32::from(value as u8 as i8),
            2 => i32::from(value as u16 as i16),
            _ => value as i32,
        };
        let tag = prefix >> 4;
        match prefix >> 2 & 3 {
            0 => {
                match tag {
                    // Input and Feature.
                    0x8 | 0xb => {
                        let lengths = if tag == 0x8 {
                            &mut inputs
                        } else {
                            &mut features
                        };
                        let start = *lengths.of(global.id)?;
                        *lengths.of(global.id)? =
                            start.checked_add(global.size.checked_mul(global.count)?)?;
                        let wanted = value & 3 == 2 && (1..=32).contains(&global.size);
                        for index in 0..if wanted { global.count.min(32) } else { 0 } {
                            let usage = match (usages[..named].get(index as usize), lowest, highest)
                            {
                                (Some(usage), ..) => *usage,
                                (None, Some(low), Some(high)) => {
                                    index.saturating_add(low).min(high)
                                }
                                _ => *usages[..named].last().unwrap_or(&0),
                            };
                            let field = (start + global.size * index, global.size as u8);
                            let place = Some((global.id, field));
                            if application == CONFIGURATION && tag == 0xb {
                                match usage {
                                    INPUT_MODE => mode = mode.or(place),
                                    SURFACE_SWITCH => surface = surface.or(place),
                                    BUTTON_SWITCH => switch = switch.or(place),
                                    _ => {}
                                }
                            }
                            if application != TOUCHPAD
                                || tag != 0x8
                                || *id.get_or_insert(global.id) != global.id
                            {
                                continue;
                            }
                            match (usage, in_finger.and_then(|n: usize| slots.get_mut(n))) {
                                (TIP, Some(slot)) => slot.tip = slot.tip.or(Some(field)),
                                (CONFIDENCE, Some(slot)) => {
                                    slot.confidence = slot.confidence.or(Some(field))
                                }
                                (CONTACT_ID, Some(slot)) => slot.id = slot.id.or(Some(field)),
                                (X, Some(slot)) => slot.x = slot.x.or(global.axis(field)),
                                (Y, Some(slot)) => slot.y = slot.y.or(global.axis(field)),
                                (CONTACT_COUNT, None) => count = count.or(Some(field)),
                                (BUTTON, None) => button = button.or(Some(field)),
                                _ => {}
                            }
                        }
                    }
                    0xa => {
                        depth = depth.checked_add(1)?;
                        let usage = usages[..named].first().copied().unwrap_or(0);
                        match depth {
                            1 => application = usage,
                            2 if application == TOUCHPAD && usage == FINGER => {
                                in_finger = Some(used);
                                used += 1;
                            }
                            _ => {}
                        }
                    }
                    0xc => {
                        depth = depth.checked_sub(1)?;
                        match depth {
                            0 => application = 0,
                            1 => in_finger = None,
                            _ => {}
                        }
                    }
                    0x9 => {}
                    _ => return None,
                }
                (named, lowest, highest) = (0, None, None);
            }
            1 => match tag {
                0x0 => global.page = value & 0xffff,
                0x1 => global.low = signed,
                // Some write a large value without room for its sign.
                0x2 if signed < global.low => global.high = i64::from(value),
                0x2 => global.high = i64::from(signed),
                0x3 => global.physical_low = signed,
                0x4 => global.physical_high = signed,
                0x5 => global.exponent = value,
                0x6 => global.unit = value,
                0x7 => global.size = value,
                0x8 => global.id = u8::try_from(value).ok().filter(|id| *id != 0)?,
                0x9 => global.count = value,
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
            2 => {
                let usage = if size == 4 {
                    value
                } else {
                    global.page << 16 | value
                };
                match tag {
                    0x0 => {
                        if let Some(free) = usages.get_mut(named) {
                            *free = usage;
                            named += 1;
                        }
                    }
                    0x1 => lowest = Some(usage),
                    0x2 => highest = Some(usage),
                    _ => {}
                }
            }
            _ => return None,
        }
    }
    let used = used.min(MAX_CONTACTS);
    let whole = |s: &Slot| s.tip.is_some() && s.id.is_some() && s.x.is_some() && s.y.is_some();
    let first = slots[..used]
        .first()
        .filter(|_| slots[..used].iter().all(whole))?;
    // Fingers and button are on when the device starts, but another system can have turned them off.
    let wanted = [(mode, MODE_TOUCHPAD), (surface, 1), (switch, 1)];
    let mut settings = [None::<Setting>; 3];
    mode?;
    for ((id, field), value) in wanted
        .into_iter()
        .filter_map(|(place, value)| Some((place?, value)))
    {
        let entry = Some((field, value));
        if let Some(same) = settings.iter_mut().flatten().find(|s| s.id == id) {
            *same.values.iter_mut().find(|v| v.is_none())? = entry;
        } else {
            let bytes = (*features.of(id)?).div_ceil(8) as usize;
            (1..MAX_FEATURE).contains(&bytes).then_some(())?;
            let values = [entry, None, None];
            *settings.iter_mut().find(|s| s.is_none())? = Some(Setting { id, bytes, values });
        }
    }
    Some(Layout {
        id: id?,
        slots,
        used,
        count: count?,
        button,
        width: first.x?.size,
        height: first.y?.size,
        settings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sample of Microsoft's "Touchpad Collection" and "Configuration Collection" pages, shortened to what matters
    /// here: two fingers to a report, 12-bit places over 100 by 60 mm, and a mouse before it.
    fn sample() -> Vec<u8> {
        // A mouse, report 1.
        let mut d = vec![
            0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09,
            0x19, 0x01, 0x29, 0x02, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, 0x81, 0x02,
            0x95, 0x06, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f,
            0x75, 0x08, 0x95, 0x02, 0x81, 0x06, 0xc0, 0xc0,
        ];
        // Touch Pad, report 4.
        d.extend([0x05, 0x0d, 0x09, 0x05, 0xa1, 0x01, 0x85, 0x04]);
        for _ in 0..2 {
            d.extend([
                0x05, 0x0d, 0x09, 0x22, 0xa1, 0x02, // Finger
                0x15, 0x00, 0x25, 0x01, 0x09, 0x47, 0x09, 0x42, 0x95, 0x02, 0x75, 0x01, 0x81,
                0x02, // confidence, tip
                0x95, 0x01, 0x75, 0x03, 0x25, 0x05, 0x09, 0x51, 0x81, 0x02, // contact ID
                0x75, 0x01, 0x95, 0x03, 0x81, 0x03, // 3 bits of nothing
                0x05, 0x01, 0x15, 0x00, 0x26, 0xff, 0x0f, 0x75, 0x10, 0x55, 0x0e, 0x65, 0x11, 0x09,
                0x30, 0x35, 0x00, 0x46, 0xe8, 0x03, 0x95, 0x01, 0x81,
                0x02, // X: 0 to 4095 is 1000 hundredths of a centimetre
                0x46, 0x58, 0x02, 0x09, 0x31, 0x81, 0x02, // Y: 600 of them
                0xc0,
            ]);
        }
        d.extend([
            0x55, 0x0c, 0x66, 0x01, 0x10, 0x47, 0xff, 0xff, 0x00, 0x00, 0x27, 0xff, 0xff, 0x00,
            0x00, 0x75, 0x10, 0x95, 0x01, 0x05, 0x0d, 0x09, 0x56, 0x81, 0x02, // scan time
            0x09, 0x54, 0x25, 0x7f, 0x95, 0x01, 0x75, 0x08, 0x81, 0x02, // contact count
            0x05, 0x09, 0x09, 0x01, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, 0x95, 0x07,
            0x81, 0x03, // button
            0x05, 0x0d, 0x85, 0x05, 0x09, 0x55, 0x09, 0x59, 0x75, 0x04, 0x95, 0x02, 0x25, 0x0f,
            0xb1, 0x02, 0xc0,
        ]);
        // Configuration: Input Mode in report 3, the switches in report 6.
        d.extend([
            0x05, 0x0d, 0x09, 0x0e, 0xa1, 0x01, 0x85, 0x03, 0x09, 0x22, 0xa1, 0x02, 0x09, 0x52,
            0x15, 0x00, 0x25, 0x0a, 0x75, 0x08, 0x95, 0x01, 0xb1, 0x02, 0xc0, 0x09, 0x22, 0xa1,
            0x00, 0x85, 0x06, 0x09, 0x57, 0x09, 0x58, 0x75, 0x01, 0x95, 0x02, 0x25, 0x01, 0xb1,
            0x02, 0x95, 0x06, 0xb1, 0x03, 0xc0, 0xc0,
        ]);
        d
    }

    /// A report 4 with (contact ID, tip, confidence, raw X, raw Y) for two fingers.
    fn report(count: u8, button: bool, fingers: [(u8, bool, bool, u16, u16); 2]) -> Vec<u8> {
        let mut r = vec![4];
        for (id, tip, confidence, x, y) in fingers {
            r.push(u8::from(confidence) | u8::from(tip) << 1 | id << 2);
            r.extend(x.to_le_bytes());
            r.extend(y.to_le_bytes());
        }
        r.extend([7, 0, count, u8::from(button)]);
        r
    }

    #[test]
    fn finds_the_fingers_and_the_setting() {
        let layout = layout(&sample()).unwrap();
        assert_eq!((layout.id, layout.used), (4, 2));
        assert_eq!((layout.width, layout.height), (100_000, 60_000));
        let mut out = [0xff; MAX_FEATURE];
        let settings: Vec<_> = layout
            .settings
            .iter()
            .flatten()
            .map(|s| (s.id, s.data(&mut out).to_vec()))
            .collect();
        assert_eq!(settings, [(3, vec![3]), (6, vec![3])]);
        // The mouse beside it is still found as before.
        let mouse = crate::report::layouts(&sample()).unwrap().mouse.unwrap();
        assert_eq!(mouse.id, Some(1));
    }

    #[test]
    fn reads_places_in_micrometres() {
        let layout = layout(&sample()).unwrap();
        let mut frames = Frames::default();
        let down = report(
            2,
            true,
            [(1, true, true, 4095, 0), (3, true, false, 819, 2048)],
        );
        let frame = frames.report(&layout, &down).unwrap();
        let contact = |id, x, y, confident| Contact {
            id,
            x,
            y,
            touching: true,
            confident,
        };
        assert_eq!(
            frame.contacts(),
            [
                contact(1, 100_000, 0, true),
                contact(3, 20_000, 30_007, false)
            ]
        );
        assert!(frame.button);
        // Only as many as the count says. Another report is not for this, and a short one is nothing.
        let one = report(1, false, [(1, false, true, 5, 5), (3, true, true, 9, 9)]);
        assert_eq!(frames.report(&layout, &one).unwrap().contacts().len(), 1);
        assert_eq!(frames.report(&layout, &[1, 0, 5, 5]), None);
        assert_eq!(frames.report(&layout, &down[..8]), None);
        assert_eq!(frames.report(&layout, &[]), None);
    }

    #[test]
    fn several_reports_are_one_moment() {
        let layout = layout(&sample()).unwrap();
        let mut frames = Frames::default();
        let two = |first: u8| {
            [
                (first, true, true, 100, 100),
                (first + 1, true, true, 200, 200),
            ]
        };
        assert_eq!(frames.report(&layout, &report(3, false, two(0))), None);
        let frame = frames.report(&layout, &report(0, false, two(2))).unwrap();
        assert_eq!(
            frame.contacts().iter().map(|c| c.id).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        // The second half was lost: the next moment starts over.
        assert_eq!(frames.report(&layout, &report(4, false, two(0))), None);
        assert_eq!(
            frames
                .report(&layout, &report(1, false, two(5)))
                .unwrap()
                .contacts()[0]
                .id,
            5
        );
        // None at all: the button alone.
        assert!(
            frames
                .report(&layout, &report(0, true, two(0)))
                .unwrap()
                .contacts()
                .is_empty()
        );
    }

    #[test]
    fn what_is_missing_leaves_the_mouse() {
        assert_eq!(layout(crate::touchpad::tests::MOUSE), None);
        let replaced = |from: &[u8], to: &[u8]| {
            let mut d = sample();
            let mut at = 0;
            while let Some(n) = d[at..].windows(from.len()).position(|w| w == from) {
                at += n;
                d[at..at + from.len()].copy_from_slice(to);
                at += from.len();
            }
            layout(&d)
        };
        assert!(replaced(&[0x09, 0x56], &[0x09, 0x56]).is_some());
        // No Input Mode, no count, no contact ID, no size.
        assert_eq!(replaced(&[0x09, 0x52], &[0x09, 0x60]), None);
        assert_eq!(replaced(&[0x09, 0x54], &[0x09, 0x60]), None);
        assert_eq!(replaced(&[0x09, 0x51], &[0x09, 0x60]), None);
        assert_eq!(replaced(&[0x65, 0x11], &[0x65, 0x00]), None);
    }

    #[test]
    fn any_descriptor_and_report_are_safe() {
        let (base, mut state) = (sample(), 0x1234_5678u32);
        for _ in 0..40_000 {
            let mut d = base.clone();
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let at = state as usize % d.len();
                d[at] = (state >> 8) as u8;
            }
            if let Some(layout) = layout(&d) {
                let mut frames = Frames::default();
                for fill in [0, 0x5a, 0xff] {
                    let mut report = [fill; 64];
                    report[0] = layout.id;
                    let _ = frames.report(&layout, &report);
                }
                for setting in layout.settings.iter().flatten() {
                    let _ = setting.data(&mut [0; MAX_FEATURE]);
                }
            }
        }
    }
}

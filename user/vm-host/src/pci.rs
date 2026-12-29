// SPDX-License-Identifier: MIT OR Apache-2.0
//! The PCI bus the guest sees when it has network cards (ADR-0067): a host bridge and the cards. Linux talks to a
//! card's registers directly, and only its configuration is imitated here. What it writes there changes the
//! imitation and never the card, apart from two registers of Broadcom's Wi-Fi cards and one of a graphics card ([`Passed`]).

use core::ops::RangeInclusive;

const SELECT: RangeInclusive<u16> = 0xcf8..=0xcfb;
const DATA: RangeInclusive<u16> = 0xcfc..=0xcff;
const ENABLED: u32 = 1 << 31;
/// The device numbers on bus 0.
const BRIDGE: u32 = 0;
const FIRST: u32 = 1;
/// No more than the kernel lends to one guest.
pub const CARDS: usize = 4;
/// A host bridge without registers: Linux wants to see one before it believes that there is a bus. The numbers are
/// Red Hat's for QEMU's plain one.
const BRIDGE_ID: u32 = 0x0008_1b36;
const BRIDGE_CLASS: u32 = 0x0600_0000;

const REGISTERS: usize = 64;
const COMMAND: usize = 1;
const MEMORY: u32 = 1 << 1;
const BUS_MASTER: u32 = 1 << 2;
const BARS: usize = 4;
/// The capabilities that Linux sees: MSI and power management, both imitated, and the card's own PCI Express one.
const MSI: usize = 16;
/// Some drivers (`alx`) refuse a card without power management. Nothing here reaches the card, which stays on.
const POWER: usize = 20;
/// Where Broadcom's Wi-Fi cards have it, because their driver goes there without looking. Ends before 0xe8.
const EXPRESS: usize = 0xac / 4;
const EXPRESS_LENGTH: usize = 15;
/// Registers of Broadcom's own, between the capabilities: which part of the card shows in its first page of registers, and the bell
/// that tells its processor of a message.
const WINDOW: usize = 0x80 / 4;
const BELL: usize = 0x98 / 4;
const BROADCOM: u32 = 0x14e4;
const WIFI: u32 = 0x0280;
/// NVIDIA's cards show their configuration in their registers too, as far in as this, and that of their sound after it. The kernel keeps those
/// pages from the guest, and here is the answer: the imitation again, and that there is no sound. A write of 0 to the maker's register at [`REARM`] lets the next interrupt come, and has to reach the card.
const NVIDIA: u32 = 0x10de;
const DISPLAY: u32 = 0x03;
const MIRROR: u64 = 0x8_8000;
const MIRROR_SIZE: u64 = 0x4000;
const REARM: u64 = 0x704;
const MSI_ENABLED: u32 = 1 << 16;
/// The driver of a sound controller changes registers of the maker's own at 0x42 to 0x4b and 0x78, which read as 0 here, so its
/// capabilities are above them. The kernel has set the real ones.
const SOUND_MSI: usize = 32;
const SOUND_POWER: usize = SOUND_MSI + 4;

/// Where the guest sees a BAR of the card's, and its size. 0 is none.
pub type Bar = [u64; 2];

/// A write that has to reach the real card: which card, where and what. The kernel decides whether it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passed {
    pub slot: usize,
    pub at: u16,
    pub value: u32,
}

pub struct Card {
    registers: [u32; REGISTERS],
    /// The bits that Linux can change.
    writable: [u32; REGISTERS],
    /// Where its MSI is.
    msi: usize,
    /// Its driver needs [`WINDOW`] and [`BELL`] of the real card.
    broadcom: bool,
    /// Where the guest looks for the configuration in the registers of a graphics card.
    mirror: Option<u64>,
}

impl Card {
    /// `read`: a register of the real card.
    pub fn new(mut read: impl FnMut(u16) -> u32, bars: &[Bar; 6]) -> Self {
        let sound = read(8) >> 24 == 4;
        let mut registers = [0; REGISTERS];
        let mut writable = [0; REGISTERS];
        for at in [0, 2, 11] {
            registers[at] = read(4 * at as u16);
        }
        // There are capabilities.
        registers[COMMAND] = 1 << 20;
        // Memory, bus master, and the old interrupt off. The card has no ports here.
        writable[COMMAND] = MEMORY | BUS_MASTER | 1 << 10;
        for (slot, &[address, size]) in bars.iter().enumerate() {
            if size == 0 {
                continue;
            }
            let kind = read(0x10 + 4 * slot as u16) & 0xf;
            registers[BARS + slot] = address as u32 | kind;
            writable[BARS + slot] = !(size - 1) as u32 & !0xf;
            if kind & 6 == 4 && slot < 5 {
                registers[BARS + slot + 1] = (address >> 32) as u32;
                writable[BARS + slot + 1] = (!(size - 1) >> 32) as u32;
            }
        }
        let express = if sound {
            None
        } else {
            Self::express(&mut read)
        };
        let (msi, power) = if sound {
            (SOUND_MSI, SOUND_POWER)
        } else {
            (MSI, POWER)
        };
        registers[13] = 4 * msi as u32;
        // One message, to a 64-bit address.
        registers[msi] = 1 << 23 | (4 * power as u32) << 8 | 0x05;
        writable[msi] = MSI_ENABLED;
        writable[msi + 1] = !3;
        writable[msi + 2] = !0;
        writable[msi + 3] = 0xffff;
        // Version 3, without waking the computer, and nothing is lost by sleeping.
        registers[power] = 3 << 16 | 0x01;
        registers[power + 1] = 1 << 3;
        writable[power + 1] = 3;
        // The end of the list.
        if let Some(from) = express {
            for at in 0..EXPRESS_LENGTH {
                registers[EXPRESS + at] = read(from + 4 * at as u16);
            }
            registers[EXPRESS] &= !0xff00;
            registers[power] |= (4 * EXPRESS as u32) << 8;
        }
        let broadcom = registers[0] & 0xffff == BROADCOM && registers[2] >> 16 == WIFI;
        if broadcom {
            writable[WINDOW] = !0;
        }
        let nvidia = registers[0] & 0xffff == NVIDIA && registers[2] >> 24 == DISPLAY;
        let mirror = (nvidia && bars[0][1] >= MIRROR + MIRROR_SIZE).then_some(bars[0][0] + MIRROR);
        Self {
            registers,
            writable,
            msi,
            broadcom,
            mirror,
        }
    }

    /// Where the card has its PCI Express capability.
    fn express(read: &mut impl FnMut(u16) -> u32) -> Option<u16> {
        let mut at = read(0x34) as u16 & 0xfc;
        for _ in 0..48 {
            if !(0x40..=0x100 - 4 * EXPRESS_LENGTH as u16).contains(&at) {
                return None;
            }
            let head = read(at);
            if head as u8 == 0x10 {
                return Some(at);
            }
            at = (head >> 8) as u16 & 0xfc;
        }
        None
    }

    /// Whether a write goes on to the real card.
    fn passes(&self, at: usize) -> bool {
        self.broadcom && (at == WINDOW || at == BELL)
    }

    pub fn bus_master(&self) -> bool {
        self.registers[COMMAND] & BUS_MASTER != 0
    }

    /// The interrupt that Linux wants when the card has news.
    pub fn vector(&self) -> Option<u8> {
        let [head, address, _, data] = self.registers[self.msi..self.msi + 4] else {
            return None;
        };
        // To a CPU, and an ordinary one: not NMI, INIT and so on.
        let ordinary = address >> 20 == 0xfee && data >> 8 & 7 <= 1;
        (head & MSI_ENABLED != 0 && ordinary && data as u8 >= 16).then_some(data as u8)
    }
}

pub struct Pci {
    selected: u32,
    pub cards: [Option<Card>; CARDS],
}

impl Pci {
    pub const fn new() -> Self {
        Self {
            selected: 0,
            cards: [const { None }; CARDS],
        }
    }

    /// The card whose configuration is shown at `address` of the memory, and how far into it that is.
    fn mirrored(&self, address: u64) -> Option<(usize, u64)> {
        self.cards.iter().enumerate().find_map(|(slot, card)| {
            let offset = address.checked_sub(card.as_ref()?.mirror?)?;
            (offset < MIRROR_SIZE).then_some((slot, offset))
        })
    }

    /// `None`: nothing of a card's is there.
    pub fn memory_read(&self, address: u64, width: usize) -> Option<u64> {
        let (slot, offset) = self.mirrored(address)?;
        // What lies above the imitation has no meaning for the driver.
        let register = self.cards[slot]
            .as_ref()?
            .registers
            .get(offset as usize / 4);
        Some((register.copied().unwrap_or(0) >> (8 * (offset & 3)) & mask(width)).into())
    }

    /// What the real card has to get of a write to the memory. Every other write to these pages is dropped.
    pub fn memory_write(&self, address: u64, width: usize, value: u64) -> Option<Passed> {
        let (slot, offset) = self.mirrored(address)?;
        ((offset, width, value) == (REARM, 4, 0)).then_some(Passed {
            slot,
            at: REARM as u16,
            value: 0,
        })
    }

    /// Without a card there is no bus either.
    pub fn owns(&self, port: u16) -> bool {
        self.cards.iter().any(Option::is_some) && (SELECT.contains(&port) || DATA.contains(&port))
    }

    pub fn read(&self, port: u16, width: usize) -> u32 {
        let value = if SELECT.contains(&port) {
            self.selected
        } else {
            self.register()
        };
        value >> (8 * (port & 3)) & mask(width)
    }

    /// The register that is selected.
    fn register(&self) -> u32 {
        let (device, at) = (
            self.selected >> 8 & 0xff_ffff,
            (self.selected >> 2 & 63) as usize,
        );
        if self.selected & ENABLED == 0 {
            return u32::MAX;
        }
        match (device & 0x7f_ffff, at) {
            (d, 0) if d == BRIDGE << 3 => BRIDGE_ID,
            (d, 2) if d == BRIDGE << 3 => BRIDGE_CLASS,
            (d, _) if d == BRIDGE << 3 => 0,
            (d, at) => match slot(d).and_then(|slot| self.cards[slot].as_ref()) {
                Some(card) => card.registers[at],
                None => u32::MAX,
            },
        }
    }

    /// `Some`: the real card has to get it too.
    pub fn write(&mut self, port: u16, width: usize, value: u32) -> Option<Passed> {
        let shift = 8 * (port & 3);
        let bits = mask(width) << shift;
        let value = value << shift;
        if SELECT.contains(&port) {
            // A byte is meant for something else that old machines have here.
            if width == 4 && port == *SELECT.start() {
                self.selected = value & !0x7f00_0003;
            }
            return None;
        }
        let at = (self.selected >> 2 & 63) as usize;
        if self.selected & ENABLED != 0
            && let Some(slot) = slot(self.selected >> 8 & 0x7f_ffff)
            && let Some(card) = &mut self.cards[slot]
        {
            let bits = bits & card.writable[at];
            card.registers[at] = card.registers[at] & !bits | value & bits;
            return (width == 4 && shift == 0 && card.passes(at)).then_some(Passed {
                slot,
                at: 4 * at as u16,
                value,
            });
        }
        None
    }
}

/// The card with this bus, device and function number.
fn slot(number: u32) -> Option<usize> {
    let slot = (number >> 3).checked_sub(FIRST)? as usize;
    (number & 7 == 0 && slot < CARDS).then_some(slot)
}

fn mask(width: usize) -> u32 {
    match width {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: u32 = FIRST;

    /// A card with a BAR of 64 bits, and MSI-X and PCI Express in its list.
    fn real(at: u16) -> u32 {
        match at {
            0 => 0x10c9_8086,
            4 => 0x0010_0406,
            8 => 0x0200_0001,
            0x10 => 0xfe80_0004,
            0x18 => 0xfe90_0000,
            0x2c => 0xa03c_8086,
            0x34 => 0x70,
            0x70 => 0xa011,
            0xa0 => 0x0002_0010,
            0xa4 => 0x1000_8cc2,
            _ => 0,
        }
    }

    fn bus() -> Pci {
        let mut pci = Pci::new();
        let bars = [
            [0xe000_0000, 0x2_0000],
            [0; 2],
            [0xe002_0000, 0x1000],
            [0; 2],
            [0; 2],
            [0; 2],
        ];
        pci.cards[0] = Some(Card::new(real, &bars));
        pci
    }

    fn get(pci: &mut Pci, device: u32, at: u32) -> u32 {
        pci.write(0xcf8, 4, ENABLED | device << 11 | at & !3);
        pci.read(0xcfc + (at & 3) as u16, 4)
    }

    fn set(pci: &mut Pci, at: u32, width: usize, value: u32) {
        pci.write(0xcf8, 4, ENABLED | CARD << 11 | at & !3);
        pci.write(0xcfc + (at & 3) as u16, width, value);
    }

    #[test]
    fn linux_finds_a_bridge_and_the_card() {
        let mut pci = bus();
        pci.write(0xcfb, 1, 1);
        assert_eq!(pci.read(0xcf8, 4), 0);
        assert_eq!(get(&mut pci, BRIDGE, 8) >> 16, 0x0600);
        assert_eq!(get(&mut pci, CARD, 0), 0x10c9_8086);
        assert_eq!(pci.read(0xcfe, 2), 0x10c9);
        assert_eq!(get(&mut pci, CARD, 8), 0x0200_0001);
        assert_eq!(get(&mut pci, CARD, 0x34), 0x40);
        assert_eq!(get(&mut pci, CARD, 0x40), 0x0080_5005);
        // Power management, PCI Express, and nothing after it: MSI-X is not shown.
        assert_eq!(get(&mut pci, CARD, 0x50), 0x0003_ac01);
        assert_eq!(get(&mut pci, CARD, 0xac), 0x0002_0010);
        assert_eq!(get(&mut pci, CARD, 0xb0), 0x1000_8cc2);
        for other in 2..32 {
            assert_eq!(get(&mut pci, other, 0), u32::MAX);
        }
        for selected in [ENABLED | 1 << 16, ENABLED | CARD << 11 | 1 << 8, CARD << 11] {
            pci.write(0xcf8, 4, selected);
            assert_eq!(pci.read(0xcfc, 4), u32::MAX, "{selected:x}");
        }
        assert!(!Pci::new().owns(0xcf8));
    }

    #[test]
    fn two_cards_do_not_mix() {
        let mut pci = bus();
        let other = |at| if at == 0 { 0xd723_10ec } else { real(at) };
        pci.cards[2] = Some(Card::new(other, &[[0; 2]; 6]));
        assert_eq!(get(&mut pci, CARD, 0), 0x10c9_8086);
        assert_eq!(get(&mut pci, CARD + 1, 0), u32::MAX);
        assert_eq!(get(&mut pci, CARD + 2, 0), 0xd723_10ec);
        // Bus master, for the second alone.
        pci.write(0xcf8, 4, ENABLED | (CARD + 2) << 11 | 4);
        pci.write(0xcfc, 2, 4);
        let masters = pci
            .cards
            .each_ref()
            .map(|card| card.as_ref().map(Card::bus_master));
        assert_eq!(masters, [Some(false), None, Some(true), None]);
    }

    #[test]
    fn a_card_without_pci_express_has_power_management() {
        let bars = [[0; 2]; 6];
        let mut pci = Pci::new();
        pci.cards[0] = Some(Card::new(|at| if at == 0x34 { 0 } else { real(at) }, &bars));
        assert_eq!(get(&mut pci, CARD, 0x40), 0x0080_5005);
        assert_eq!(get(&mut pci, CARD, 0x50), 0x0003_0001);
        assert_eq!(get(&mut pci, CARD, 0xac), 0);
    }

    #[test]
    fn broadcoms_wifi_gets_two_registers() {
        // What reaches a card, of whole writes everywhere.
        let passed = |vendor: u32, class: u32| {
            let mut pci = Pci::new();
            let card = |at| match at {
                0 => vendor,
                8 => class << 16,
                at => real(at),
            };
            pci.cards[1] = Some(Card::new(card, &[[0; 2]; 6]));
            let mut passed = Vec::new();
            for at in (0..256).step_by(4) {
                pci.write(0xcf8, 4, ENABLED | (CARD + 1) << 11 | at);
                passed.extend(pci.write(0xcfc, 4, 0x1800_1000));
                // Parts of a register do not reach it.
                for (port, width) in [(0xcfc, 1), (0xcfc, 2), (0xcfe, 2), (0xcfe, 4)] {
                    assert_eq!(pci.write(port, width, 1), None);
                }
            }
            pci.write(0xcf8, 4, ENABLED | (CARD + 1) << 11 | 0x80);
            pci.write(0xcfc, 4, 0x1810_3000);
            (passed, pci.read(0xcfc, 4))
        };
        let to = |at| Passed {
            slot: 1,
            at,
            value: 0x1800_1000,
        };
        assert_eq!(
            passed(0x43ba_14e4, 0x0280),
            (vec![to(0x80), to(0x98)], 0x1810_3000)
        );
        // Broadcom's wired cards, and others' Wi-Fi.
        assert_eq!(passed(0x1682_14e4, 0x0200), (vec![], 0));
        assert_eq!(passed(0x095a_8086, 0x0280), (vec![], 0));
        // A sound controller has its MSI there.
        assert_eq!(passed(0xa171_8086, 0x0403).0, vec![]);
    }

    #[test]
    fn a_graphics_card_shows_its_configuration_in_its_registers() {
        let card = |vendor: u32, class: u32| {
            let read = move |at| match at {
                0 => 0x1f11_0000 | vendor,
                8 => class << 16,
                at => real(at),
            };
            let mut bars = [[0; 2]; 6];
            bars[0] = [0x8000_0000, 0x100_0000];
            let mut pci = Pci::new();
            pci.cards[1] = Some(Card::new(read, &bars));
            pci
        };
        let pci = card(NVIDIA, 0x0300);
        assert_eq!(pci.memory_read(0x8008_8000, 4), Some(0x1f11_10de));
        assert_eq!(pci.memory_read(0x8008_8002, 2), Some(0x1f11));
        assert_eq!(pci.memory_read(0x8008_8488, 4), Some(0));
        assert_eq!(pci.memory_read(0x8008_8ffe, 4), Some(0));
        // Its sound over HDMI, which `nouveau` asks for.
        assert_eq!(pci.memory_read(0x8008_a15c, 4), Some(0));
        for outside in [0, 0x8008_7ffc, 0x8008_c000, u64::MAX] {
            assert_eq!(pci.memory_read(outside, 4), None);
            assert_eq!(pci.memory_write(outside, 4, 0), None);
        }
        // Of all writes there, one reaches the card.
        let passed: Vec<Passed> = (0x8008_8000..0x8008_c000)
            .flat_map(|at| {
                [(1, 0), (2, 0), (4, 0), (4, 1), (8, 0)].map(|(width, value)| (at, width, value))
            })
            .filter_map(|(at, width, value)| pci.memory_write(at, width, value))
            .collect();
        let rearm = Passed {
            slot: 1,
            at: 0x704,
            value: 0,
        };
        assert_eq!(passed, [rearm]);
        // Another maker's, and NVIDIA's sound.
        for pci in [card(0x8086, 0x0300), card(NVIDIA, 0x0403)] {
            assert_eq!(pci.memory_read(0x8008_8000, 4), None);
            assert_eq!(pci.memory_write(0x8008_8704, 4, 0), None);
        }
    }

    #[test]
    fn a_sound_controller_keeps_the_makers_registers_free() {
        let read = |at| match at {
            0 => 0xa171_8086,
            8 => 0x0403_0031,
            _ => real(at),
        };
        let mut pci = Pci::new();
        pci.cards[0] = Some(Card::new(read, &[[0; 2]; 6]));
        assert_eq!(get(&mut pci, CARD, 0x34), 0x80);
        assert_eq!(get(&mut pci, CARD, 0x80), 0x0080_9005);
        assert_eq!(get(&mut pci, CARD, 0x90), 0x0003_0001);
        for at in [0x40, 0x44, 0x48, 0x78] {
            set(&mut pci, at, 4, u32::MAX);
            assert_eq!(get(&mut pci, CARD, at), 0);
        }
        set(&mut pci, 0x84, 4, 0xfee0_0000);
        set(&mut pci, 0x8c, 2, 0x31);
        set(&mut pci, 0x82, 2, 1);
        // What AMD's driver does next to it changes nothing.
        set(&mut pci, 0x42, 1, 2);
        assert_eq!(pci.cards[0].as_ref().unwrap().vector(), Some(0x31));
    }

    #[test]
    fn a_bar_tells_its_size() {
        let mut pci = bus();
        assert_eq!(get(&mut pci, CARD, 0x10), 0xe000_0004);
        set(&mut pci, 0x10, 4, u32::MAX);
        assert_eq!(get(&mut pci, CARD, 0x10), 0xfffe_0004);
        set(&mut pci, 0x14, 4, u32::MAX);
        assert_eq!(get(&mut pci, CARD, 0x14), u32::MAX);
        set(&mut pci, 0x18, 4, u32::MAX);
        assert_eq!(get(&mut pci, CARD, 0x18), 0xffff_f000);
        set(&mut pci, 0x1c, 4, u32::MAX);
        assert_eq!(get(&mut pci, CARD, 0x1c), 0);
    }

    #[test]
    fn an_interrupt_needs_all_of_its_parts() {
        let mut pci = bus();
        let vector = |pci: &Pci| pci.cards[0].as_ref().unwrap().vector();
        set(&mut pci, 0x44, 4, 0xfee0_0000);
        set(&mut pci, 0x4c, 2, 0x31);
        assert_eq!(vector(&pci), None);
        set(&mut pci, 0x42, 2, 1);
        assert_eq!(vector(&pci), Some(0x31));
        for data in [0x431, 0x231, 0x0f] {
            set(&mut pci, 0x4c, 2, data);
            assert_eq!(vector(&pci), None);
        }
        set(&mut pci, 0x4c, 2, 0x31);
        set(&mut pci, 0x44, 4, 0x1000);
        assert_eq!(vector(&pci), None);
    }

    #[test]
    fn linux_changes_only_what_it_may() {
        let mut pci = bus();
        let before = (0..64)
            .map(|at| get(&mut pci, CARD, 4 * at))
            .collect::<Vec<_>>();
        for value in [u32::MAX, 0] {
            for at in 0..256 {
                for width in [1, 2, 4] {
                    set(&mut pci, at, width, value);
                }
            }
            for at in 0..64 {
                let changed = get(&mut pci, CARD, 4 * at) ^ before[at as usize];
                let card = pci.cards[0].as_ref().unwrap();
                assert_eq!(changed & !card.writable[at as usize], 0, "{at}");
            }
        }
        assert!(!pci.cards[0].as_ref().unwrap().bus_master());
        // Every selection, port and width: no panic.
        for selected in (0..32).map(|bit| 1 << bit).chain([u32::MAX, 0]) {
            pci.write(0xcf8, 4, selected);
            for port in 0xcf8..=0xcff {
                for width in 0..9 {
                    pci.read(port, width);
                    pci.write(port, width, u32::MAX);
                    pci.write(0xcf8, 4, selected);
                }
            }
        }
    }
}

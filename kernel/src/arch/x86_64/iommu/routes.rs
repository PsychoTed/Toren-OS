// SPDX-License-Identifier: MIT OR Apache-2.0

//! Which IOMMU a device's accesses go through, and with which numbers they arrive there. Pure
//! logic: `tools/kernel-host-tests` runs the tests. VT-d specification 5.20, sections 3.12.1 and 8.3,
//! and AMD's 3.10, section 5.2.2. Groups: Access Control Services in the PCI Express specification.

use super::tables::{Covers, Range, Scope, Unit};
use alloc::vec::Vec;

/// Segment, bus, device and function.
pub type Address = (u16, u8, u8, u8);

/// How accesses from behind a bridge look on the other side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// PCI Express on both sides: with the number of the device that made them. A port of the
    /// computer itself,
    Root,
    /// the port of a switch that leads up,
    Up,
    /// or one that leads down, next to its others.
    Down,
    /// Express above and older PCI below: all with the number 0 on the bus behind it.
    ToPci,
    /// Older PCI above: with the bridge's own number.
    Pci,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Bridge {
    pub kind: Kind,
    /// The bus behind it, and the last one behind that.
    pub first: u8,
    pub last: u8,
}

/// One PCI function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub address: Address,
    /// Class, subclass and interface.
    pub class: u32,
    pub bridge: Option<Bridge>,
    /// It sends up, to the IOMMU, also what a neighbour could take.
    pub guards: bool,
    /// A port that also sends up what comes from below it for below it. Without, those devices reach each other.
    pub forwards: bool,
}

fn behind(place: &Place, bus: u8) -> bool {
    place.bridge.is_some_and(|bridge| place.address.1 < bridge.first && (bridge.first..=bridge.last).contains(&bus))
}

/// The place that a scope leads to.
pub fn find<'a>(places: &'a [Place], segment: u16, scope: &Scope) -> Option<&'a Place> {
    let mut bus = scope.bus;
    let mut place: Option<&Place> = None;
    for &(device, function) in &scope.path {
        if let Some(above) = place {
            bus = above.bridge?.first;
        }
        place = Some(places.iter().find(|place| place.address == (segment, bus, device, function))?);
    }
    place
}

/// Does the scope mean this device?
pub fn means(places: &[Place], segment: u16, scope: &Scope, address: Address) -> bool {
    address.0 == segment
        && find(places, segment, scope)
            .is_some_and(|place| place.address == address || scope.bridge && behind(place, address.1))
}

/// The unit that a device's accesses go through: one that lists it, or the one for all others.
pub fn unit(units: &[Unit], places: &[Place], address: Address) -> Option<usize> {
    let lists = |unit: &Unit| {
        unit.devices.iter().any(|scope| means(places, unit.segment, scope, address))
            || unit.segment == address.0 && unit.amd.devices.iter().any(|numbers| numbers.have(number(address)))
    };
    units
        .iter()
        .position(lists)
        .or_else(|| units.iter().position(|unit| unit.segment == address.0 && unit.covers == Covers::Rest))
}

/// Does the firmware want the device to keep reaching the range?
pub fn keeps(range: &Range, places: &[Place], address: Address) -> bool {
    range.devices.iter().any(|scope| means(places, range.segment, scope, address))
        || range.numbers.is_some_and(|(first, last)| {
            range.segment == address.0 && (first..=last).contains(&number(address))
        })
}

/// Bus, device and function as an IOMMU sees them.
fn number((_, bus, device, function): Address) -> u16 {
    u16::from(bus) << 8 | u16::from(device) << 3 | u16::from(function)
}

/// The highest number that arrives at one of AMD's units, from the devices that are there.
pub fn highest(unit: &Unit, places: &[Place]) -> u16 {
    let listed = places.iter().filter(|place| place.address.0 == unit.segment).map(|place| number(place.address));
    let numbers = listed.flat_map(|number| {
        let mine = unit.amd.devices.iter().filter(move |numbers| numbers.have(number));
        mine.flat_map(move |numbers| [number, numbers.alias.unwrap_or(0)])
    });
    numbers.chain(unit.amd.special.iter().map(|special| special.0)).max().unwrap_or(0)
}

/// Is a unit there for graphics alone?
pub fn only_graphics(unit: &Unit, places: &[Place]) -> bool {
    unit.covers != Covers::Rest
        && !unit.devices.is_empty()
        && unit.devices.iter().all(|scope| {
            find(places, unit.segment, scope).is_some_and(|place| place.class >> 16 == 3)
        })
}

/// The numbers that a device's accesses can arrive with: its own, and those that older PCI bridges
/// on the way put there, or that AMD's table says. `None` without memory for them.
pub fn sources(unit: &Unit, places: &[Place], address: Address) -> Option<Vec<u16>> {
    let (segment, mut bus, ..) = address;
    let mut sources = Vec::new();
    // Each step goes to a lower bus.
    sources.try_reserve_exact(256 + unit.amd.devices.len()).ok()?;
    sources.push(number(address));
    for alias in unit.amd.devices.iter().filter(|numbers| numbers.have(number(address))).filter_map(|numbers| numbers.alias) {
        if !sources.contains(&alias) {
            sources.push(alias);
        }
    }
    while let Some((above, bridge)) = places.iter().find_map(|place| {
        let bridge = place.bridge.filter(|bridge| bridge.first == bus && place.address.1 < bus)?;
        (place.address.0 == segment).then_some((place.address, bridge))
    }) {
        let more = match bridge.kind {
            Kind::Root | Kind::Up | Kind::Down => None,
            Kind::ToPci => Some(number((segment, bridge.first, 0, 0))),
            Kind::Pci => Some(number(above)),
        };
        if let Some(more) = more.filter(|more| !sources.contains(more)) {
            sources.push(more);
        }
        bus = above.1;
    }
    sources.shrink_to_fit();
    Some(sources)
}

/// Which devices can reach each other without an IOMMU in between, or look the same to it. For each
/// place the first one of its group. `None` without memory.
pub fn groups(units: &[Unit], places: &[Place]) -> Option<Vec<usize>> {
    let mut groups = Vec::new();
    groups.try_reserve_exact(places.len()).ok()?;
    groups.extend(0..places.len());
    let mut join = |one: usize, other: usize| {
        let (low, high) = (groups[one].min(groups[other]), groups[one].max(groups[other]));
        if low != high {
            groups.iter_mut().filter(|group| **group == high).for_each(|group| *group = low);
        }
    };
    for (index, place) in places.iter().enumerate() {
        let (segment, bus, device, _) = place.address;
        // What turns at a place reaches that place and all behind it.
        let mut reach = |at: usize| {
            join(index, at);
            for (other, _) in places.iter().enumerate().filter(|(_, other)| other.address.0 == segment && behind(&places[at], other.address.1)) {
                join(index, other);
            }
        };
        match place.bridge.map(|bridge| bridge.kind) {
            Some(Kind::ToPci | Kind::Pci) => reach(index),
            // What turns in the port stays below it, whatever it does towards its neighbours.
            Some(Kind::Root) if !place.guards || !place.forwards => reach(index),
            Some(Kind::Down) if place.guards && !place.forwards => reach(index),
            Some(Kind::Down) if !place.guards => {
                // The switch may send it out through any of its ports.
                let up = places.iter().position(|up| up.address.0 == segment && up.bridge.is_some_and(|bridge| bridge.first == bus) && up.address.1 < bus);
                reach(up.unwrap_or(index));
            }
            _ => {}
        }
        if !place.guards {
            let same = |other: &Place| (other.address.0, other.address.1, other.address.2) == (segment, bus, device);
            places.iter().enumerate().filter(|(_, other)| same(other)).for_each(|(other, _)| if other != index { reach(other) });
        }
        for alias in aliases(units, place.address) {
            let has = |other: &Place| other.address.0 == segment && (number(other.address) == alias || aliases(units, other.address).any(|other| other == alias));
            places.iter().enumerate().filter(|(_, other)| has(other)).for_each(|(other, _)| join(index, other));
        }
    }
    Some(groups)
}

/// The other numbers that AMD's tables say a device uses.
fn aliases(units: &[Unit], address: Address) -> impl Iterator<Item = u16> {
    let units = units.iter().filter(move |unit| unit.segment == address.0);
    units.flat_map(move |unit| unit.amd.devices.iter().filter(move |numbers| numbers.have(number(address))).filter_map(|numbers| numbers.alias))
}

/// Which numbers an interrupt from a device can arrive with, given the [`sources`] of the device:
/// only its own, or behind older bridges any on the buses that they put there (VT-d 5.1.1).
pub fn senders(sources: &[u16]) -> Senders {
    let bus = |source: &u16| (source >> 8) as u8;
    match sources {
        [one] => Senders::One(*one),
        // An empty list does not come from `sources`. Nobody has a number on a bus below 1 and above 0.
        _ => Senders::Buses(
            sources.iter().map(bus).min().unwrap_or(1),
            sources.iter().map(bus).max().unwrap_or(0),
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Senders {
    One(u16),
    /// From the first bus to the last.
    Buses(u8, u8),
}

#[cfg(test)]
mod tests {
    use super::super::tables::{Amd, Numbers};
    use super::*;
    use alloc::vec;

    fn device(bus: u8, device: u8, class: u32) -> Place {
        Place { address: (0, bus, device, 0), class, bridge: None, guards: false, forwards: true }
    }

    fn bridge(bus: u8, device: u8, kind: Kind, first: u8, last: u8) -> Place {
        Place { address: (0, bus, device, 0), class: 0x06_0400, bridge: Some(Bridge { kind, first, last }), guards: true, forwards: true }
    }

    /// Graphics and USB on the first bus, a disk behind a port, and an older PCI bus behind another.
    fn places() -> Vec<Place> {
        vec![
            device(0, 2, 0x03_0000),
            device(0, 0x14, 0x0c_0330),
            bridge(0, 0x1c, Kind::Root, 1, 1),
            device(1, 0, 0x01_0802),
            bridge(0, 0x1d, Kind::Root, 2, 4),
            bridge(2, 0, Kind::ToPci, 3, 4),
            device(3, 5, 0x0c_0330),
            bridge(3, 6, Kind::Pci, 4, 4),
            device(4, 1, 0x02_0000),
        ]
    }

    fn listing(devices: Vec<Scope>) -> Unit {
        Unit { segment: 0, base: 0x1000, size: 0x1000, covers: Covers::Listed, devices, chips: vec![], amd: Amd::default() }
    }

    fn scope(bridge: bool, path: &[(u8, u8)]) -> Scope {
        Scope { bridge, bus: 0, path: path.to_vec() }
    }

    #[test]
    fn a_unit_that_lists_a_device_goes_before_the_one_for_the_rest() {
        let rest = Unit { covers: Covers::Rest, ..listing(vec![]) };
        let units = [rest, listing(vec![scope(false, &[(2, 0)])]), listing(vec![scope(true, &[(0x1d, 0)])])];
        let places = places();
        let of = |bus, device| unit(&units, &places, (0, bus, device, 0));
        assert_eq!(of(0, 2), Some(1));
        assert_eq!(of(0, 0x14), Some(0));
        assert_eq!(of(1, 0), Some(0));
        assert_eq!((of(0, 0x1d), of(2, 0), of(4, 1)), (Some(2), Some(2), Some(2)));
        assert_eq!(unit(&units, &places, (1, 0, 2, 0)), None);
        assert_eq!(unit(&units[1..], &places, (0, 0, 0x14, 0)), None);
    }

    #[test]
    fn the_way_goes_over_bridges() {
        let places = places();
        let at = |path: &[(u8, u8)]| find(&places, 0, &scope(false, path)).map(|place| place.address);
        assert_eq!(at(&[(0x1d, 0), (0, 0), (6, 0), (1, 0)]), Some((0, 4, 1, 0)));
        assert_eq!(at(&[(0x14, 0), (0, 0)]), None);
        assert_eq!(at(&[(0x1c, 0), (1, 0)]), None);
        assert_eq!(at(&[]), None);
        // An endpoint is only itself.
        assert!(!means(&places, 0, &scope(false, &[(0x1c, 0)]), (0, 1, 0, 0)));
    }

    #[test]
    fn graphics_alone() {
        let places = places();
        assert!(only_graphics(&listing(vec![scope(false, &[(2, 0)])]), &places));
        assert!(!only_graphics(&listing(vec![scope(false, &[(2, 0)]), scope(false, &[(0x14, 0)])]), &places));
        assert!(!only_graphics(&listing(vec![scope(false, &[(3, 0)])]), &places));
        assert!(!only_graphics(&listing(vec![]), &places));
    }

    #[test]
    fn numbers_behind_older_bridges() {
        let places = places();
        let plain = listing(vec![]);
        assert_eq!(sources(&plain, &places, (0, 0, 0x14, 0)).unwrap(), [0x00a0]);
        assert_eq!(sources(&plain, &places, (0, 1, 0, 0)).unwrap(), [0x0100]);
        assert_eq!(sources(&plain, &places, (0, 3, 5, 0)).unwrap(), [0x0328, 0x0300]);
        assert_eq!(sources(&plain, &places, (0, 4, 1, 0)).unwrap(), [0x0408, 0x0330, 0x0300]);
        assert_eq!(senders(&[0x00a0]), Senders::One(0x00a0));
        assert_eq!(senders(&[0x0408, 0x0330, 0x0300]), Senders::Buses(3, 4));
        // Bridges that say they are behind each other.
        let loops = [bridge(1, 0, Kind::Pci, 2, 2), bridge(2, 0, Kind::Pci, 1, 1), device(2, 1, 0)];
        assert_eq!(sources(&plain, &loops, (0, 2, 1, 0)).unwrap(), [0x0208, 0x0100]);
    }

    fn grouped(units: &[Unit], places: &[Place]) -> Vec<usize> {
        groups(units, places).unwrap()
    }

    #[test]
    fn an_older_bus_is_one_group() {
        // The bridge at 2:0.0 with all behind it. The ports above send everything up.
        assert_eq!(grouped(&[], &places()), [0, 1, 2, 3, 4, 5, 5, 5, 5]);
        // A port that does not is one with what is behind it.
        let mut open = places();
        open[4].guards = false;
        assert_eq!(grouped(&[], &open), [0, 1, 2, 3, 4, 4, 4, 4, 4]);
    }

    #[test]
    fn a_switch_that_sends_nothing_up_is_one_group() {
        let mut places = vec![
            bridge(0, 1, Kind::Root, 1, 4),
            bridge(1, 0, Kind::Up, 2, 4),
            bridge(2, 0, Kind::Down, 3, 3),
            bridge(2, 1, Kind::Down, 4, 4),
            device(3, 0, 0x02_0000),
            device(4, 0, 0x01_0802),
            device(0, 2, 0x03_0000),
        ];
        assert_eq!(grouped(&[], &places), [0, 1, 2, 3, 4, 5, 6]);
        // A port up need not send anything up: all it gets from below goes there.
        places[1].guards = false;
        assert_eq!(grouped(&[], &places), [0, 1, 2, 3, 4, 5, 6]);
        places[3].guards = false;
        assert_eq!(grouped(&[], &places), [0, 1, 1, 1, 1, 1, 6]);
        // The same numbers on another segment have nothing to do with it.
        places[5].address.0 = 1;
        assert_eq!(grouped(&[], &places), [0, 1, 1, 1, 1, 5, 6]);
    }

    #[test]
    fn a_port_that_cannot_send_back_up() {
        // As in Intel's 100 series: apart from its neighbours, but one group with all behind it.
        let mut places = vec![
            bridge(0, 0x1c, Kind::Root, 1, 1),
            bridge(0, 0x1c, Kind::Root, 2, 5),
            device(1, 0, 0x02_0000),
            bridge(2, 0, Kind::Up, 3, 5),
            bridge(3, 0, Kind::Down, 4, 4),
            bridge(3, 1, Kind::Down, 5, 5),
            device(4, 0, 0x02_8000),
            device(5, 0, 0x01_0802),
        ];
        places[1].address.3 = 4;
        assert_eq!(grouped(&[], &places), [0, 1, 2, 3, 4, 5, 6, 7]);
        // The port of a switch keeps it to what is behind that port.
        places[4].forwards = false;
        assert_eq!(grouped(&[], &places), [0, 1, 2, 3, 4, 5, 4, 7]);
        places[0].forwards = false;
        places[1].forwards = false;
        assert_eq!(grouped(&[], &places), [0, 1, 0, 1, 1, 1, 1, 1]);
        // One that sends nothing up is one group with its neighbours too.
        places[0].guards = false;
        assert_eq!(grouped(&[], &places), [0; 8]);
    }

    #[test]
    fn functions_of_one_chip() {
        let function = |function, guards| Place { address: (0, 0, 0x1f, function), guards, ..device(0, 0x1f, 0x0c_0500) };
        assert_eq!(grouped(&[], &[function(0, false), device(0, 0x14, 0), function(2, false)]), [0, 1, 0]);
        assert_eq!(grouped(&[], &[function(0, true), function(2, true)]), [0, 1]);
        // One that takes the short way reaches the other.
        assert_eq!(grouped(&[], &[function(0, true), function(2, false)]), [0, 0]);
        // Ports of one chip, and what is behind them.
        let mut ports = [bridge(0, 0x1c, Kind::Root, 1, 1), bridge(0, 0x1c, Kind::Root, 2, 2), device(1, 0, 0), device(2, 0, 0)];
        ports[1].address.3 = 4;
        assert_eq!(grouped(&[], &ports), [0, 1, 2, 3]);
        ports[0].guards = false;
        assert_eq!(grouped(&[], &ports), [0, 0, 0, 0]);
    }

    #[test]
    fn numbers_that_two_devices_use() {
        let mut unit = listing(vec![]);
        // Graphics uses the number of USB, and the disk one of nobody, as the card on the last bus.
        unit.amd.devices = vec![
            Numbers { first: 0x10, last: 0x10, alias: Some(0xa0) },
            Numbers { first: 0x100, last: 0x100, alias: Some(0x700) },
            Numbers { first: 0x408, last: 0x408, alias: Some(0x700) },
        ];
        assert_eq!(grouped(core::slice::from_ref(&unit), &places()), [0, 0, 2, 3, 4, 3, 3, 3, 3]);
        unit.segment = 1;
        assert_eq!(grouped(&[unit], &places()), [0, 1, 2, 3, 4, 5, 5, 5, 5]);
    }

    #[test]
    fn numbers_from_the_table() {
        let places = places();
        let all = Numbers { first: 0, last: 0x3ff, alias: None };
        let mut unit = Unit { amd: Amd { devices: vec![all], special: vec![(0xa0, 0)], ..Amd::default() }, ..listing(vec![]) };
        let of = |unit: &Unit, address| super::unit(core::slice::from_ref(unit), &places, address);
        assert_eq!((of(&unit, (0, 3, 5, 0)), of(&unit, (0, 4, 1, 0)), of(&unit, (1, 0, 2, 0))), (Some(0), None, None));
        assert_eq!(highest(&unit, &places), 0x0330);
        // The disk uses the number of something that is not there.
        unit.amd.devices.push(Numbers { first: 0x100, last: 0x1ff, alias: Some(0x0500) });
        assert_eq!(sources(&unit, &places, (0, 1, 0, 0)).unwrap(), [0x0100, 0x0500]);
        assert_eq!(sources(&unit, &places, (0, 0, 2, 0)).unwrap(), [0x0010]);
        assert_eq!(highest(&unit, &places), 0x0500);
        unit.amd.devices.clear();
        assert_eq!(highest(&unit, &places), 0xa0);

        let range = Range { base: 0x1000, end: 0x2000, segment: 0, devices: vec![], numbers: Some((0x10, 0xff)) };
        assert!(keeps(&range, &places, (0, 0, 2, 0)) && keeps(&range, &places, (0, 0, 31, 7)));
        assert!(!keeps(&range, &places, (0, 1, 0, 0)) && !keeps(&range, &places, (1, 0, 2, 0)));
    }
}

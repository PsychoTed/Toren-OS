// SPDX-License-Identifier: MIT OR Apache-2.0

//! Which IOMMU a device's accesses go through, and with which numbers they arrive there. Pure
//! logic: `tools/kernel-host-tests` runs the tests. VT-d specification 5.20, sections 3.12.1 and 8.3.

use super::tables::{Covers, Scope, Unit};
use alloc::vec::Vec;

/// Segment, bus, device and function.
pub type Address = (u16, u8, u8, u8);

/// How accesses from behind a bridge look on the other side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// PCI Express on both sides: with the number of the device that made them.
    Express,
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
    let lists = |unit: &Unit| unit.devices.iter().any(|scope| means(places, unit.segment, scope, address));
    units
        .iter()
        .position(lists)
        .or_else(|| units.iter().position(|unit| unit.segment == address.0 && unit.covers == Covers::Rest))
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
/// on the way put there. `None` without memory for them.
pub fn sources(places: &[Place], address: Address) -> Option<Vec<u16>> {
    let number = |bus: u8, device: u8, function: u8| u16::from(bus) << 8 | u16::from(device) << 3 | u16::from(function);
    let (segment, mut bus, device, function) = address;
    let mut sources = Vec::new();
    // Each step goes to a lower bus.
    sources.try_reserve_exact(256).ok()?;
    sources.push(number(bus, device, function));
    while let Some((above, bridge)) = places.iter().find_map(|place| {
        let bridge = place.bridge.filter(|bridge| bridge.first == bus && place.address.1 < bus)?;
        (place.address.0 == segment).then_some((place.address, bridge))
    }) {
        let more = match bridge.kind {
            Kind::Express => None,
            Kind::ToPci => Some(number(bridge.first, 0, 0)),
            Kind::Pci => Some(number(above.1, above.2, above.3)),
        };
        if let Some(more) = more.filter(|more| !sources.contains(more)) {
            sources.push(more);
        }
        bus = above.1;
    }
    sources.shrink_to_fit();
    Some(sources)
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
    use super::*;
    use alloc::vec;

    fn device(bus: u8, device: u8, class: u32) -> Place {
        Place { address: (0, bus, device, 0), class, bridge: None }
    }

    fn bridge(bus: u8, device: u8, kind: Kind, first: u8, last: u8) -> Place {
        Place { address: (0, bus, device, 0), class: 0x06_0400, bridge: Some(Bridge { kind, first, last }) }
    }

    /// Graphics and USB on the first bus, a disk behind a port, and an older PCI bus behind another.
    fn places() -> Vec<Place> {
        vec![
            device(0, 2, 0x03_0000),
            device(0, 0x14, 0x0c_0330),
            bridge(0, 0x1c, Kind::Express, 1, 1),
            device(1, 0, 0x01_0802),
            bridge(0, 0x1d, Kind::Express, 2, 4),
            bridge(2, 0, Kind::ToPci, 3, 4),
            device(3, 5, 0x0c_0330),
            bridge(3, 6, Kind::Pci, 4, 4),
            device(4, 1, 0x02_0000),
        ]
    }

    fn listing(devices: Vec<Scope>) -> Unit {
        Unit { segment: 0, base: 0x1000, size: 0x1000, covers: Covers::Listed, devices, chips: vec![] }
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
        assert_eq!(sources(&places, (0, 0, 0x14, 0)).unwrap(), [0x00a0]);
        assert_eq!(sources(&places, (0, 1, 0, 0)).unwrap(), [0x0100]);
        assert_eq!(sources(&places, (0, 3, 5, 0)).unwrap(), [0x0328, 0x0300]);
        assert_eq!(sources(&places, (0, 4, 1, 0)).unwrap(), [0x0408, 0x0330, 0x0300]);
        assert_eq!(senders(&[0x00a0]), Senders::One(0x00a0));
        assert_eq!(senders(&[0x0408, 0x0330, 0x0300]), Senders::Buses(3, 4));
        // Bridges that say they are behind each other.
        let loops = [bridge(1, 0, Kind::Pci, 2, 2), bridge(2, 0, Kind::Pci, 1, 1), device(2, 1, 0)];
        assert_eq!(sources(&loops, (0, 2, 1, 0)).unwrap(), [0x0208, 0x0100]);
    }
}

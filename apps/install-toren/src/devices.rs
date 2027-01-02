// SPDX-License-Identifier: MIT OR Apache-2.0
//! The devices of the computer that a person asks about, and what Toren can do with each. The kernel says which driver has
//! them (`sys_info`, kind 9). What is on USB, as Bluetooth and cameras mostly are, is not among them.

use crate::ids;
use crate::network::Network;
use crate::pci_names::name;
use crate::wifi::NO_CARD;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::sysinfo::Records;
use toren_gui::app::MsgId;

/// The tag of a device in the kernel's answer.
const FUNCTION: u16 = 2;
/// What the kernel says about a driver, as far as it matters here.
const NONE: u8 = 0;
const NOT_STARTED: u8 = 1;
const DENIED: u8 = 5;
const NOT_LENT: u8 = 14;
const TO_FETCH: u8 = 15;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    Graphics,
    Sound,
    Wifi,
    Wired,
    Disk,
    Usb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Works {
    Yes,
    /// It does not run while installing.
    HasDriver,
    /// Toren draws on the screen that the firmware set up.
    Picture,
    /// The installed Toren fetches its driver.
    ToFetch,
    /// Nothing is connected that could show it.
    NeedsCable,
    /// The computer cannot shield it, so it waits until the person has decided.
    NotNow,
    No,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Device {
    pub kind: Kind,
    /// The maker's, or its numbers.
    pub name: String,
    pub works: Works,
}

impl Kind {
    pub fn said(self) -> MsgId {
        match self {
            Self::Graphics => ids::DEVICE_GRAPHICS,
            Self::Sound => ids::DEVICE_SOUND,
            Self::Wifi => ids::DEVICE_WIFI,
            Self::Wired => ids::DEVICE_WIRED,
            Self::Disk => ids::DEVICE_DISK,
            Self::Usb => ids::DEVICE_USB,
        }
    }
}

impl Works {
    pub fn said(self) -> MsgId {
        match self {
            Self::Yes => ids::DEVICE_WORKS,
            Self::HasDriver => ids::DEVICE_HAS_DRIVER,
            Self::Picture => ids::DEVICE_PICTURE,
            Self::ToFetch => ids::DEVICE_TO_FETCH,
            Self::NeedsCable => ids::DEVICE_NEEDS_CABLE,
            Self::NotNow => ids::DEVICE_NOT_NOW,
            Self::No => ids::DEVICE_NO_DRIVER,
        }
    }
}

/// `answer` is the kernel's. The same device twice, as USB controllers often are, is one line.
pub fn devices(answer: &[u8], network: &Network) -> Vec<Device> {
    let functions = Records::new(answer).filter(|record| record.tag == FUNCTION);
    let class = |record: &libtoren::sysinfo::Record<'_>| record.u32(12);
    // The older kind of USB controller beside a new one has the same sockets.
    let has_xhci = functions
        .clone()
        .any(|function| class(&function) == 0x0c_0330);
    let mut all: Vec<Device> = functions
        .filter_map(|function| {
            let kind = match class(&function) >> 8 {
                0x0300..=0x03ff => Kind::Graphics,
                0x0401 | 0x0403 => Kind::Sound,
                // Wi-Fi cards say "another network controller".
                0x0280 => Kind::Wifi,
                0x0200 => Kind::Wired,
                0x0100..=0x01ff | 0x0805 => Kind::Disk,
                0x0c03 if class(&function) == 0x0c_0330 || !has_xhci => Kind::Usb,
                _ => return None,
            };
            let works = match (kind, function.u8(7)) {
                (_, TO_FETCH) => Works::ToFetch,
                (Kind::Graphics, driver) if class(&function) >> 8 != 0x0302 || driver != NONE => {
                    Works::Picture
                }
                (_, NONE) => Works::No,
                (_, NOT_STARTED) => Works::HasDriver,
                (Kind::Wifi | Kind::Wired, DENIED | NOT_LENT) => Works::NotNow,
                (Kind::Wifi, _) if network.status == Some(NO_CARD) => Works::No,
                (Kind::Wired, _) if !network.cable => Works::NeedsCable,
                _ => Works::Yes,
            };
            let (vendor, product) = (function.u16(8), function.u16(10));
            let name = match name(vendor, product) {
                Some((maker, "")) => maker.into(),
                Some((maker, product)) => format!("{maker} {product}"),
                None => format!("{vendor:04x}:{product:04x}"),
            };
            Some(Device { kind, name, works })
        })
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::function;

    #[test]
    fn what_a_person_asks_about() {
        let answer = [
            function(0x8086, 0xa0ed, 0x0c_0330, 3),
            function(0x8086, 0xa0ed, 0x0c_0330, 3),
            function(0x8086, 0x1c26, 0x0c_0320, NONE),
            function(0x8086, 0xa082, 0x06_0100, NONE),
            function(0x10de, 0x1f08, 0x03_0000, 2),
            function(0x10de, 0x1f11, 0x03_0000, TO_FETCH),
            function(0x10de, 0x10f9, 0x04_0300, NONE),
            function(0x1022, 0x1487, 0x04_0300, NOT_STARTED),
            function(0x8086, 0x2723, 0x02_8000, 3),
            function(0x10ec, 0x8168, 0x02_0000, NOT_LENT),
            function(0x8086, 0x2822, 0x01_0400, NONE),
            function(0x144d, 0xa808, 0x01_0802, 4),
        ]
        .concat();
        let mut network = Network::default();
        let all = |network: &Network| {
            let said = devices(&answer, network).into_iter();
            said.map(|d| (d.kind, d.name, d.works)).collect::<Vec<_>>()
        };
        assert_eq!(
            all(&network),
            [
                (Kind::Graphics, "NVIDIA".into(), Works::Picture),
                (Kind::Graphics, "NVIDIA".into(), Works::ToFetch),
                (Kind::Sound, "AMD".into(), Works::HasDriver),
                (Kind::Sound, "NVIDIA".into(), Works::No),
                (Kind::Wifi, "Intel Wi-Fi 6 AX200".into(), Works::Yes),
                (
                    Kind::Wired,
                    "Realtek RTL8111/8168/8411".into(),
                    Works::NotNow
                ),
                (Kind::Disk, "Intel".into(), Works::No),
                (Kind::Disk, "Samsung SM981/PM981".into(), Works::Yes),
                (Kind::Usb, "Intel".into(), Works::Yes),
            ]
        );
        network.status = Some(NO_CARD);
        assert_eq!(all(&network)[4].2, Works::No, "Linux has no driver for it");
        // An answer that was cut or is something else.
        assert!(devices(&answer[..20], &network).is_empty());
        assert!(devices(b"", &network).is_empty());
    }

    #[test]
    fn a_network_card_works_when_it_has_a_cable() {
        let answer = function(0x8086, 0x15b8, 0x02_0000, 3);
        let mut network = Network::default();
        assert_eq!(devices(&answer, &network)[0].works, Works::NeedsCable);
        network.cable = true;
        assert_eq!(devices(&answer, &network)[0].works, Works::Yes);
        // Without a newer controller the older one has the sockets.
        let answer = function(0x8086, 0x1c26, 0x0c_0320, NONE);
        let old = devices(&answer, &network);
        assert_eq!((old[0].kind, old[0].works), (Kind::Usb, Works::No));
    }
}

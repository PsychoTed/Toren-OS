// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which devices the drivers of a guest say that they drive (ADR-0071, section 3). The lists come from Linux's own tables
//! (`tools/driver-vm/device-list.py`, which also describes them) and are part of the system. Nothing here allocates.
#![no_std]

#[cfg(test)]
extern crate std;

/// What a PCI device says about itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Device {
    pub vendor: u16,
    pub product: u16,
    /// Of the card that the chip sits on.
    pub subvendor: u16,
    pub subproduct: u16,
    /// Class, subclass and programming interface, most significant first.
    pub class: u32,
}

/// What one line of a list stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Entry {
    vendor: u16,
    /// The first and the last.
    products: (u16, u16),
    subvendor: Option<u16>,
    subproduct: Option<u16>,
    /// The first bytes of the class, and how many bits of it come after them.
    class: (u32, u32),
}

impl Entry {
    fn read(line: &str) -> Option<Self> {
        let (line, class) = match line.split_once('@') {
            Some((line, class)) => (line, Some(class)),
            None => (line, None),
        };
        let (line, sub) = match line.split_once('/') {
            Some((line, sub)) => (line, Some(sub.split_once(':')?)),
            None => (line, None),
        };
        let (vendor, products) = line.split_once(':')?;
        let products = match products.split_once('-') {
            Some((first, last)) => (number(first)?, number(last)?),
            None => match some(products)? {
                Some(one) => (one, one),
                None => (0, u16::MAX),
            },
        };
        let (subvendor, subproduct) = match sub {
            Some((vendor, product)) => (some(vendor)?, some(product)?),
            None => (None, None),
        };
        let class = match class {
            Some(text) if matches!(text.len(), 2 | 4 | 6) && is_hex(text) => (
                u32::from_str_radix(text, 16).ok()?,
                24 - 4 * text.len() as u32,
            ),
            Some(_) => return None,
            None => (0, 24),
        };
        Some(Self {
            vendor: number(vendor)?,
            products,
            subvendor,
            subproduct,
            class,
        })
    }

    fn is(&self, device: &Device) -> bool {
        self.vendor == device.vendor
            && (self.products.0..=self.products.1).contains(&device.product)
            && self.subvendor.is_none_or(|one| one == device.subvendor)
            && self.subproduct.is_none_or(|one| one == device.subproduct)
            && self.class.0 == (device.class & 0xff_ffff) >> self.class.1
    }
}

/// `from_str_radix` alone would take a sign.
fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn number(text: &str) -> Option<u16> {
    (text.len() == 4 && is_hex(text))
        .then(|| u16::from_str_radix(text, 16).ok())
        .flatten()
}

/// `*` is any number. `None`: it is neither.
fn some(text: &str) -> Option<Option<u16>> {
    if text == "*" {
        Some(None)
    } else {
        number(text).map(Some)
    }
}

/// Does the text name a guest? Anything else is not a list.
pub fn is_list(text: &str) -> bool {
    text.lines().any(|line| line.starts_with("guest "))
}

/// Linux's name of the first driver in `list` that takes `device` in the guest called `guest`. A line that is not understood stands for
/// no device.
pub fn driver<'a>(list: &'a str, guest: &str, device: &Device) -> Option<&'a str> {
    let mut driver = None;
    let mut ours = false;
    for line in list.lines() {
        if let Some(name) = line.strip_prefix("guest ") {
            (ours, driver) = (name == guest, None);
        } else if !ours {
            continue;
        } else if let Some(name) = line.strip_prefix("driver ") {
            driver = Some(name);
        } else if driver.is_some() && Entry::read(line).is_some_and(|entry| entry.is(device)) {
            return driver;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETWORK: &str = include_str!("../../../tools/driver-vm/devices/network.txt");
    const SOUND: &str = include_str!("../../../tools/driver-vm/devices/sound.txt");
    const GRAPHICS: &str = include_str!("../../../tools/driver-vm/devices/graphics.txt");

    fn device(vendor: u16, product: u16, class: u32) -> Device {
        Device {
            vendor,
            product,
            subvendor: 0x1043,
            subproduct: 0x1234,
            class,
        }
    }

    #[test]
    fn every_line_is_understood() {
        for (list, least) in [(NETWORK, 900), (SOUND, 90), (GRAPHICS, 2)] {
            let mut entries = 0;
            for line in list.lines().filter(|line| !line.starts_with('#')) {
                if !line.starts_with("driver ") && !line.starts_with("guest ") {
                    assert!(Entry::read(line).is_some(), "{line}");
                    entries += 1;
                }
            }
            assert!(entries >= least, "{entries}");
        }
    }

    /// The kernel lets the guest write two registers of the real configuration of every Wi-Fi card of Broadcom's in the list, because
    /// `brcmfmac` needs it (`is_broadcom_wifi`). Another driver must not get that by being added to the guest.
    #[test]
    fn only_one_driver_for_broadcom() {
        let mut driver = "";
        for line in NETWORK.lines() {
            if let Some(name) = line.strip_prefix("driver ") {
                driver = name;
            } else if line.starts_with("14e4:") {
                assert_eq!(driver, "brcmfmac", "{line}");
            }
        }
    }

    /// Cards that have worked in Toren, and some that must not be taken.
    #[test]
    fn known_devices() {
        let network =
            |vendor, product, class| driver(NETWORK, "network", &device(vendor, product, class));
        assert_eq!(network(0x10ec, 0x8168, 0x02_0000), Some("r8169"));
        assert_eq!(network(0x10ec, 0xd723, 0x02_8000), Some("rtw88_8723de"));
        // The Wi-Fi of an Asus GL504GV, and that of a GL753VD, which Linux knows by its board as well.
        assert_eq!(network(0x8086, 0xa370, 0x02_8000), Some("iwlwifi"));
        let board = |subvendor, subproduct| Device {
            subvendor,
            subproduct,
            ..device(0x8086, 0x095a, 0x02_8000)
        };
        assert_eq!(
            driver(NETWORK, "network", &board(0x8086, 0x9010)),
            Some("iwlwifi")
        );
        assert_eq!(driver(NETWORK, "network", &board(0x8086, 0x1234)), None);
        assert_eq!(network(0x8086, 0x10c9, 0x02_0000), Some("igb"));
        assert_eq!(network(0x14e4, 0x43ba, 0x02_8000), Some("brcmfmac"));
        // The same chip that says it is something else, one without firmware, one without a free driver, and a wired one.
        for (product, class) in [
            (0x43ba, 0x02_0000),
            (0x4433, 0x02_8000),
            (0x43a0, 0x02_8000),
            (0x1682, 0x02_0000),
        ] {
            assert_eq!(network(0x14e4, product, class), None, "{product:04x}");
        }
        // ath11k and ath12k are not in the guest.
        assert_eq!(network(0x17cb, 0x1103, 0x02_8000), None);

        let sound = |vendor, product| driver(SOUND, "sound", &device(vendor, product, 0x04_0300));
        assert_eq!(sound(0x8086, 0xa170), Some("snd_hda_intel"));
        assert_eq!(sound(0x1022, 0x1487), Some("snd_hda_intel"));
        assert_eq!(sound(0x10de, 0x10f9), None);

        let graphics =
            |vendor, product, class| driver(GRAPHICS, "graphics", &device(vendor, product, class));
        for product in [0x1e04, 0x1f11, 0x1f82, 0x2182] {
            assert_eq!(graphics(0x10de, product, 0x03_0000), Some("nouveau"));
        }
        assert_eq!(graphics(0x10de, 0x1f11, 0x03_0200), Some("nouveau"));
        // Its sound, a GTX 1050, an RTX 3060, and Intel's.
        assert_eq!(graphics(0x10de, 0x1f11, 0x04_0300), None);
        assert_eq!(graphics(0x10de, 0x1c8d, 0x03_0000), None);
        assert_eq!(graphics(0x10de, 0x2503, 0x03_0000), None);
        assert_eq!(graphics(0x8086, 0x3e9b, 0x03_0000), None);
    }

    #[test]
    fn what_an_entry_stands_for() {
        let list = "guest network\n8086:0001\ndriver a\n8086:0002/*:9074\n8086:0003/1043:*@0280\ndriver b\n8086:0002\n1022:*@040300\n";
        let on = |product, subproduct, class| {
            let card = device(0x8086, product, class);
            driver(list, "network", &Device { subproduct, ..card })
        };
        assert_eq!(on(1, 0, 0), None, "before the first driver");
        assert_eq!(on(2, 0x9074, 0), Some("a"));
        assert_eq!(on(2, 0x9075, 0), Some("b"));
        assert_eq!(on(3, 0, 0x02_8001), Some("a"));
        assert_eq!(on(3, 0, 0x02_0000), None);
        assert_eq!(
            driver(list, "network", &device(0x1022, 0xffff, 0x04_0300)),
            Some("b")
        );
        assert_eq!(
            driver(list, "network", &device(0x1022, 0xffff, 0x04_0380)),
            None
        );
    }

    #[test]
    fn nonsense_is_no_device() {
        for line in [
            "",
            ":",
            "*:0001",
            "8086",
            "8086:",
            "8086:+001",
            "8086:001",
            "8086:00011",
            "8086:0001-",
            "8086:0001/",
            "8086:0001/1",
            "8086:0001@",
            "8086:0001@2",
            "8086:0001@+2",
            "8086:0001@02000000",
            "8086:0001 ",
            "8086:\u{e5}\u{e5}",
        ] {
            assert_eq!(Entry::read(line), None, "{line}");
        }
    }
}

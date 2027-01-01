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
    // A guest may have several parts.
    let mut ours = false;
    let lines = list.lines().filter(move |line| {
        if let Some(name) = line.strip_prefix("guest ") {
            ours = name == guest;
            return false;
        }
        ours
    });
    driver_in(lines, device)
}

/// The files of a package: Linux and its RAM disk.
pub const FILES: usize = 2;
/// The most packages in a list, and bytes in a file and in a package. A list with more is damaged.
pub const PACKAGES: usize = 16;
pub const FILE_BYTES: u64 = 64 << 20;
pub const PACKAGE_BYTES: u64 = 96 << 20;

/// A driver package: a guest that is fetched after the installation (ADR-0071, section 3).
#[derive(Clone, Copy, Debug)]
pub struct Package<'a> {
    /// That of its release, which no other package ever has.
    pub name: &'a str,
    /// Which kind of guest it is.
    pub guest: &'a str,
    /// All its lines, and how many of their bytes come before the first file and before the first driver.
    text: &'a str,
    title: usize,
    head: usize,
}

/// A file of a package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct File<'a> {
    /// What the guest's host calls it: `linux`, `ramdisk`.
    pub what: &'a str,
    pub length: u64,
    pub sha384: [u8; 48],
    /// What it is called where it is fetched.
    pub name: &'a str,
}

impl<'a> File<'a> {
    fn read(line: &'a str) -> Option<Self> {
        let mut words = line.strip_prefix("file ")?.split(' ');
        let (what, length, hash, name) =
            (words.next()?, words.next()?, words.next()?, words.next()?);
        let length = length
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| length.parse().ok())??;
        if words.next().is_some()
            || hash.len() != 96
            || !is_hex(hash)
            || name.is_empty()
            || !(1..=FILE_BYTES).contains(&length)
        {
            return None;
        }
        let mut sha384 = [0; 48];
        for (i, byte) in sha384.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self {
            what,
            length,
            sha384,
            name,
        })
    }
}

impl<'a> Package<'a> {
    /// The lines that say what its files are.
    pub fn head(&self) -> &'a str {
        &self.text[self.title..self.head]
    }

    /// All that the list says about it, which [`packages`] reads again.
    pub fn whole(&self) -> &'a str {
        self.text
    }

    pub fn files(&self) -> impl Iterator<Item = File<'a>> + use<'a> {
        self.head().lines().filter_map(File::read)
    }

    /// Linux's name of its first driver that takes `device`.
    pub fn driver(&self, device: &Device) -> Option<&'a str> {
        driver_in(self.text[self.head..].lines(), device)
    }

    /// Linux and its RAM disk, each once, and no line that is not understood.
    fn is_whole(&self) -> bool {
        let one = |what| self.files().filter(|file| file.what == what).count() == 1;
        !self.name.is_empty()
            && one("linux")
            && one("ramdisk")
            && self.head().lines().count() == FILES
            && self.files().map(|file| file.length).sum::<u64>() <= PACKAGE_BYTES
    }
}

/// The packages in `list`, in their order: `package NAME GUEST`, its files, and then its drivers and their devices as in the other lists.
pub fn packages(list: &str) -> impl Iterator<Item = Package<'_>> {
    let mut rest = list;
    core::iter::from_fn(move || {
        loop {
            let (line, after) = rest.split_once('\n')?;
            let from = rest;
            rest = after;
            let Some(title) = line.strip_prefix("package ") else {
                continue;
            };
            let until = |next: &str, text: &str| text.find(next).map_or(text.len(), |at| at + 1);
            // The line's own end is in it, for a package or a driver right after it.
            let title_end = line.len() + 1;
            let text = &from[..line.len() + until("\npackage ", &from[line.len()..])];
            let head = line.len() + until("\ndriver ", &text[line.len()..]);
            let (name, guest) = title.split_once(' ').unwrap_or((title, ""));
            return Some(Package {
                name,
                guest,
                text,
                title: title_end,
                head,
            });
        }
    })
}

/// Is it a list of packages that is whole? `known` says which guests there can be. An empty list is one: there are no packages.
pub fn are_packages(list: &str, known: impl Fn(&str) -> bool) -> bool {
    (list.is_empty() || list.starts_with("package ") && list.ends_with('\n'))
        && packages(list).count() <= PACKAGES
        && packages(list).all(|package| {
            package.is_whole()
                && known(package.guest)
                && packages(list)
                    .filter(|other| other.name == package.name)
                    .count()
                    == 1
        })
}

fn driver_in<'a>(lines: impl Iterator<Item = &'a str>, device: &Device) -> Option<&'a str> {
    let mut driver = None;
    for line in lines {
        if let Some(name) = line.strip_prefix("driver ") {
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

    const HASH: &str = "b1a48a7c80a52da0750426e18b005116ef2a864963af809cb67e294bd71dd64256a51afedf471af31ffe0e46c5e9145e";

    fn package(name: &str, guest: &str, length: u64) -> std::string::String {
        std::format!(
            "package {name} {guest}\nfile linux 5 {HASH} a\nfile ramdisk {length} {HASH} b\n"
        )
    }

    #[test]
    fn packages_and_what_they_drive() {
        let list = package("one", "graphics", 4097)
            + "driver nouveau\n10de:1e00-1fff@03\n"
            + &package("two", "graphics", 1)
            + "driver amdgpu\n1002:*@03\n"
            + &package("three", "graphics", 1);
        assert!(are_packages(&list, |guest| guest == "graphics"));
        assert!(!are_packages(&list, |guest| guest == "sound"));
        let drives = |device: &Device| packages(&list).position(|one| one.driver(device).is_some());
        assert_eq!(drives(&device(0x10de, 0x1f11, 0x03_0000)), Some(0));
        assert_eq!(drives(&device(0x1002, 0x1f11, 0x03_0000)), Some(1));
        assert_eq!(drives(&device(0x8086, 0x1f11, 0x03_0000)), None);
        let one = packages(&list).next().unwrap();
        assert_eq!(
            (one.name, one.guest, one.head().lines().count()),
            ("one", "graphics", 2)
        );
        assert!(one.whole().starts_with("package one") && one.whole().ends_with("@03\n"));
        assert!(are_packages(one.whole(), |_| true));
        let bare = packages("package a b\npackage c d\ndriver e\n1002:*\n")
            .map(|one| (one.name, one.head(), one.driver(&device(0x1002, 1, 0))));
        assert_eq!(
            bare.collect::<std::vec::Vec<_>>(),
            [("a", "", None), ("c", "", Some("e"))]
        );
        let file = one.files().nth(1).unwrap();
        assert_eq!((file.what, file.length, file.name), ("ramdisk", 4097, "b"));
        assert_eq!((file.sha384[0], file.sha384[47]), (0xb1, 0x5e));
        assert_eq!(
            packages(&list)
                .map(|one| one.name)
                .collect::<std::vec::Vec<_>>(),
            ["one", "two", "three"]
        );
    }

    #[test]
    fn a_damaged_list_of_packages_is_none() {
        let good = package("one", "graphics", 1);
        let fine = |list: &str| are_packages(list, |_| true);
        assert!(fine("") && fine(&good));
        let twice = good.clone() + &good;
        let many: std::string::String = (0..=PACKAGES)
            .map(|i| package(&std::format!("p{i}"), "graphics", 1))
            .collect();
        for bad in [
            "\u{fffd}",
            "guest graphics\n",
            "package one graphics\n",
            &good[..good.len() - 1],
            &good[1..],
            &good.replace("linux", "ramdisk"),
            &good.replace("ramdisk", "other"),
            &good.replace("linux 5", "linux 0"),
            &good.replace("linux 5", "linux +5"),
            &good.replace("linux 5", "linux 67108865"),
            &good
                .replace("linux 5", "linux 67108864")
                .replace("ramdisk 1", "ramdisk 67108864"),
            &good.replace("b1a4", "b1a"),
            &good.replace("b1a4", "+1a4"),
            &good.replace(" a\n", " a c\n"),
            &good.replace(" a\n", "\n"),
            &(good.clone() + "file linux\n"),
            &twice,
            &many,
        ] {
            assert!(!fine(bad), "{bad}");
        }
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

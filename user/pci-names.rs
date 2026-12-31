// SPDX-License-Identifier: MIT OR Apache-2.0
//! Readable names for PCI devices, as `hwinfo` and the installer's window list them: common network, Wi-Fi and storage
//! controllers, and the maker of others. The IDs were checked against pci.ids (2025-03); the
//! names are our own short forms. A missing device costs nothing but its name.

/// Vendor, its name, and its known devices.
type Vendor = (u16, &'static str, &'static [(u16, &'static str)]);

const VENDORS: &[Vendor] = &[
    (0x1002, "AMD", &[]),
    (0x1022, "AMD", &[]),
    (0x10de, "NVIDIA", &[]),
    (
        0x10ec,
        "Realtek",
        &[
            (0x8125, "RTL8125 (2.5 Gbit/s)"),
            (0x8136, "RTL810xE"),
            (0x8161, "RTL8111/8168/8411"),
            (0x8168, "RTL8111/8168/8411"),
            (0x8179, "RTL8188EE"),
            (0x818b, "RTL8192EE"),
            (0x8723, "RTL8723AE"),
            (0x8812, "RTL8812AE"),
            (0x8821, "RTL8821AE"),
            (0x8852, "RTL8852AE"),
            (0xb723, "RTL8723BE"),
            (0xb822, "RTL8822BE"),
            (0xb852, "RTL8852BE"),
            (0xc821, "RTL8821CE"),
            (0xc822, "RTL8822CE"),
            (0xc82f, "RTL8822CE"),
            (0xc852, "RTL8852CE"),
            (0xd723, "RTL8723DE"),
        ],
    ),
    (0x1179, "Toshiba", &[]),
    (
        0x11ab,
        "Marvell",
        &[(0x2b38, "88W8897"), (0x4380, "88E8057")],
    ),
    (0x126f, "Silicon Motion", &[]),
    (0x1344, "Micron", &[]),
    (
        0x144d,
        "Samsung",
        &[
            (0xa802, "SM951/PM951"),
            (0xa804, "SM961/PM961"),
            (0xa808, "SM981/PM981"),
            (0xa809, "980"),
            (0xa80a, "980 PRO/PM9A1"),
        ],
    ),
    (
        0x14c3,
        "MediaTek",
        &[
            (0x0608, "MT7921K"),
            (0x0616, "MT7922"),
            (0x7615, "MT7615E"),
            (0x7630, "MT7630E"),
            (0x7922, "MT7922"),
            (0x7961, "MT7921"),
        ],
    ),
    (
        0x14e4,
        "Broadcom",
        &[
            (0x1682, "BCM57762"),
            (0x1686, "BCM57766"),
            (0x16b1, "BCM57781"),
            (0x4331, "BCM4331"),
            (0x4353, "BCM43224"),
            (0x4359, "BCM43228"),
            (0x4365, "BCM43142"),
            (0x43a0, "BCM4360"),
            (0x43a3, "BCM4350"),
            (0x43b1, "BCM4352"),
            (0x43ba, "BCM43602"),
            (0x43ec, "BCM4356"),
            (0x4727, "BCM4313"),
        ],
    ),
    (0x15b7, "SanDisk/WD", &[]),
    (
        0x168c,
        "Qualcomm Atheros",
        &[
            (0x002a, "AR928X"),
            (0x002b, "AR9285"),
            (0x002e, "AR9287"),
            (0x0030, "AR93xx"),
            (0x0032, "AR9485"),
            (0x0034, "AR9462"),
            (0x0036, "QCA9565"),
            (0x003e, "QCA6174"),
            (0x0041, "QCA6164"),
            (0x0042, "QCA9377"),
        ],
    ),
    (
        0x17cb,
        "Qualcomm",
        &[
            (0x1101, "QCA6390"),
            (0x1103, "QCNFA765"),
            (0x1107, "WCN785x"),
        ],
    ),
    (
        0x1969,
        "Qualcomm Atheros",
        &[
            (0x1083, "AR8151"),
            (0x1091, "AR8161"),
            (0x10a1, "QCA8171"),
            (0x2062, "AR8152"),
            (0xe091, "Killer E220x"),
            (0xe0a1, "Killer E2400"),
            (0xe0b1, "Killer E2500"),
        ],
    ),
    (0x1987, "Phison", &[]),
    (
        0x1af4,
        "Virtio",
        &[
            (0x1000, "network"),
            (0x1001, "disk"),
            (0x1041, "network"),
            (0x1042, "disk"),
        ],
    ),
    (0x1b21, "ASMedia", &[(0x0612, "ASM1061/1062")]),
    (0x1b4b, "Marvell", &[(0x2b42, "88W8997")]),
    (0x1c5c, "SK hynix", &[]),
    (
        0x1d6a,
        "Aquantia",
        &[(0x07b1, "AQC107"), (0x94c0, "AQC113CS"), (0xd107, "AQC107")],
    ),
    (0x1e0f, "KIOXIA", &[]),
    (0x2646, "Kingston", &[]),
    (
        0x8086,
        "Intel",
        &[
            (0x0082, "Centrino Advanced-N 6205"),
            (0x0085, "Centrino Advanced-N 6205"),
            (0x08b1, "Wireless 7260"),
            (0x08b2, "Wireless 7260"),
            (0x095a, "Wireless 7265"),
            (0x095b, "Wireless 7265"),
            (0x100e, "82540EM"),
            (0x10d3, "82574L"),
            (0x125b, "I226-LM"),
            (0x125c, "I226-V"),
            (0x1502, "82579LM"),
            (0x1503, "82579V"),
            (0x153a, "I217-LM"),
            (0x153b, "I217-V"),
            (0x1559, "I218-V"),
            (0x155a, "I218-LM"),
            (0x156f, "I219-LM"),
            (0x1570, "I219-V"),
            (0x15a0, "I218-LM"),
            (0x15a1, "I218-V"),
            (0x15a2, "I218-LM"),
            (0x15a3, "I218-V"),
            (0x15b7, "I219-LM"),
            (0x15b8, "I219-V"),
            (0x15f2, "I225-LM"),
            (0x15f3, "I225-V"),
            (0x24f3, "Wireless 8260"),
            (0x24f4, "Wireless 8260"),
            (0x24fd, "Wireless 8265/8275"),
            (0x2526, "Wireless-AC 9260/9560"),
            (0x2723, "Wi-Fi 6 AX200"),
            (0x2725, "Wi-Fi 6E AX210"),
            (0x272b, "Wi-Fi 7 BE200"),
            (0xa0f0, "Wi-Fi 6 AX201"),
        ],
    ),
    (0xc0a9, "Crucial", &[]),
];

/// The maker, and the device's name or an empty text.
pub fn name(vendor: u16, device: u16) -> Option<(&'static str, &'static str)> {
    let (_, maker, devices) = VENDORS.iter().find(|entry| entry.0 == vendor)?;
    let known = devices.iter().find(|entry| entry.0 == device);
    Some((maker, known.map_or("", |entry| entry.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_known_devices_and_the_makers_of_others() {
        assert_eq!(name(0x10ec, 0x8168), Some(("Realtek", "RTL8111/8168/8411")));
        assert_eq!(name(0x8086, 0x9d03), Some(("Intel", "")));
        assert_eq!(name(0x1234, 0x1111), None);
    }

    #[test]
    fn every_entry_can_be_found() {
        for (index, (vendor, maker, devices)) in VENDORS.iter().enumerate() {
            assert!(VENDORS[..index].iter().all(|other| other.0 != *vendor));
            for (device, text) in *devices {
                assert_eq!(name(*vendor, *device), Some((*maker, *text)));
            }
        }
    }
}

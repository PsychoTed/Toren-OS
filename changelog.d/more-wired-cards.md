### Added
- **The Linux guest has drivers for more network cards** (ADR-0067): Intel 10 Gbit, Aquantia, Atheros and Killer, and Marvell
  Yukon 2 on PCI, and firmware for Realtek's wired cards.
- **`xhci-driver` hands 721 kinds of USB network adapters to the Linux guest**: wired ones from Realtek, ASIX, Microchip,
  Aquantia and Davicom, and Wi-Fi from Realtek, Ralink and MediaTek. The guest has their drivers and firmware. For them the
  driver now also sends control data to the device, receives up to 64 KiB at a time and passes on USB 3 speed.
- The guest has drivers for built-in Wi-Fi from Intel, Realtek and MediaTek, which are not lent to it yet, and firmware for
  Intel's 7265. With several cards it takes the one with a cable before Wi-Fi.
- Images get this guest in a later change. None of the new drivers has been tried with a real card or adapter.

### Changed
- The touchpad driver no longer prints the first eight reports of a touchpad.

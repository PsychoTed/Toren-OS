### Review findings DOS-160: PCI BARs and firmware-reserved ranges

- A driver no longer gets MMIO for a BAR that overlaps a firmware-reserved
  memory map range. A reserved entry under 256 KiB blocks any overlap; a
  larger one counts as an address window and is accepted only when it holds
  the whole BAR, as Linux 6.2 does for EfiMemoryMappedIO. The kernel's own
  register access (xHCI handoff, virtio status, MSI-X) follows the same rule.
- The boot log names each driver BAR that overlaps a reserved range, and a
  denied grant names the range.
- Still open as DOS-220 (#540): ACPI PNP0C02 motherboard resources (`_CRS`),
  which need AML.
- Size: about +1 KiB of kernel text. The release kernel was already over the
  soft limit (531 KiB of 512) on main before this change.

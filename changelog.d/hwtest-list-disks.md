### Hardware test: every disk listed

- In the hardware test boot, `ahci-driver` and `nvme-driver` first run once on every AHCI and NVMe controller with the new `list` mode: they print each disk's model and size (serial hidden), read no sector and end. A normal boot still serves only the first disk found; before this, the log named only that one (DOS-217).
- `hwinfo` shows such a controller as "driver listed its disks" (PCI driver state 13).
- `nvme-driver` now prints its disk line before it creates the I/O queues.
- The `hwtest-release` QEMU check adds a second AHCI disk and an NVMe disk and requires both drivers to list them.

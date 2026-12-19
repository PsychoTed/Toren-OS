# Hardware compatibility

Machines Toren OS has been run on, and what worked. Toren OS is an early
prototype: an entry here means "someone tried it", not "supported".
`?` means not tested or not recorded. Nothing below is guessed; add a row
only from a real run.

## Results

| Machine | CPU (generation) | Chipset / platform | Firmware | Boot | Keyboard / mouse | Storage (controller + result) | GUI | Hypervisor | Date + Toren commit/version | Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| Asus mini PC | Intel i5-7200U (Kaby Lake) | ? | UEFI | OK (USB stick) | USB keyboard + mouse OK | AHCI, SanDisk SD8SBAT128G1002 119 GiB: read + GPT OK (PR #322) | Desktop + launcher + terminal OK | ? | 2026-12-16, main after PR #322 | High-speed USB stick needs one retry each boot ([DOS-166, #271](https://github.com/PsychoTed/Toren-OS/issues/271)). VT-x + EPT + VT-d per Intel ARK; VT-d BIOS option not checked. |
| Lenovo ThinkPad | Intel i5-3230M (Ivy Bridge) | ? | ? | ? | ? | ? | ? | Tests pass under KVM nested on Linux Mint host (Intel VT-x) | 2026-12-13, ? | CPU has no VT-d, so no device passthrough. Results: [HYPERVISOR\_TEST\_RESULTS](HYPERVISOR_TEST_RESULTS.md). |
| AMD laptop | AMD E2-9000e | ? | ? | ? | ? | ? | ? | Tests pass (SVM + NPT) under KVM | 2026-12-13, ? | IBPB + RSB fill mitigation verified via KVM. |
| Desktop | AMD Ryzen 7 5700X3D (Zen 3) | ? | ? | Not tested | ? | ? | ? | ? | ?, ? | |
| Asus Laptop | Intel i7-8750H (Coffee Lake-H), 12 threads, 32 GB | Intel + NVIDIA RTX 2060 (Turing) | UEFI | OK (an earlier ISO did not boot) | USB: xHCI 00:14.0 OK, ASUS keyboard 0b05:1866 OK. Touchpad is I2C (ELAN1200, I2C1 0x15, GSI 95): `i2c-hid-driver` from issue #334. Firmware leaves BAR0 of 00:15.0/15.1 unassigned with memory decode off (2026-12-19 hwtest log); the kernel now assigns one, not yet tested | AHCI 00:17.0 (2 KiB BAR5 granted), Seagate ST1000LX015 1 TB HDD: read + GPT (3 partitions) OK, not served | Not tested | ? | 2026-12-16, ? | Second xHCI 01:00.2 (most likely the RTX 2060's USB-C controller) fails with "unsupported register offset". |
| Microsoft Surface Pro 2 | Intel Core i5 (Haswell) | ? | UEFI only | OK with Secure Boot off | Touch Cover 2 (045e:07a7) does not work yet (no boot protocol; work in progress). Only one USB port; USB hubs are not supported | AHCI 00:1f.2, HFS128G3AMNB-2200A 119 GiB: read + GPT (4 partitions) OK, not served | ? | ? | 2026-12-16, ? | Planned install target. Secure Boot must be turned off. |

## How to report a machine

1. Boot the ISO from USB. Start with the **Toren OS** entry; if it fails,
   try **Toren OS (boot trace)** and the other boot trace entries
   (PCI off, BSP only, PS/2 off), and **Toren OS (USB off)**. For the
   desktop, use **Toren OS (GUI)**. Note which entries you tried.
2. If you reach the shell, run `hwinfo` and take one photo of the
   screen. It shows the Toren version and commit, CPU (brand, family,
   model), RAM, firmware type, security tier, ACPI/IOMMU, the storage,
   USB and display controllers with their PCI address, vendor:device and
   driver state (running, ended and why, crashed with vector and
   address, denied, not started), the disk
   (driver, model, size, partition table) and the screen. Secure Boot is
   not read by Toren yet: write down what the firmware setup says.
3. If the boot stops before the shell, take a photo of the boot log,
   including the last lines before the hang or crash. A driver that
   crashes prints one line such as `PCI 0000:00:14.0: xhci-driver
   (pid 9) faulted: vector 14 rip=0x... addr=0x... (not_mapped)`.
4. Open an issue (or a PR against this file) with: machine model, the
   entries you tried, the photos, and what you saw working or failing
   (keyboard, mouse, GUI). USB devices behind a controller are not in
   `hwinfo`; the boot log lists them as `xhci-driver: ...` lines, as
   `root port N` or, behind USB hubs, `hub port N.a.b` (root port, then
   the hub ports).

**Your disks are safe.** The normal boot entries never write to a disk
that does not already hold a Toren TFS pool: such disks are only read
(identify, partition table). Toren never formats a disk on real hardware
without an explicit installer confirmation (see
[STORAGE\_DRIVERS](STORAGE_DRIVERS.md)).

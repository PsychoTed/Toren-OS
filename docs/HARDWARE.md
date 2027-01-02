# Hardware compatibility

Machines Toren OS has been run on, and what worked. Toren OS is an early
prototype: an entry here means "someone tried it", not "supported".
`?` means not tested or not recorded. Nothing below is guessed; add a row
only from a real run.

## Results

| Machine | CPU (generation) | Chipset / platform | Firmware | Boot | Keyboard / mouse | Storage (controller + result) | GUI | Hypervisor | Date + Toren commit/version | Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| Asus mini PC | Intel i5-7200U (Kaby Lake) | ? | UEFI | OK (USB stick) | USB keyboard + mouse OK | AHCI, SanDisk SD8SBAT128G1002 119 GiB: read + GPT OK (PR #322) | Desktop + launcher + terminal OK | ? | 2026-12-16, main after PR #322 | High-speed USB stick needs one retry each boot ([DOS-166, #271](https://github.com/PsychoTed/Toren-OS/issues/271)). VT-x + EPT + VT-d per Intel ARK; VT-d BIOS option not checked. Linux programs in C and Rust, also with threads, ran with `linux` from a test image on 2026-12-22, with times in [COMPATIBILITY](COMPATIBILITY.md#on-toren). Chromium ran from a test image on 2026-12-25, and five small Windows text programs through Wine. |
| Lenovo ThinkPad | Intel i5-3230M (Ivy Bridge) | ? | ? | ? | ? | ? | ? | Tests pass under KVM nested on Linux Mint host (Intel VT-x) | 2026-12-13, ? | CPU has no VT-d, so no device passthrough. Results: [HYPERVISOR\_TEST\_RESULTS](HYPERVISOR_TEST_RESULTS.md). |
| HP Laptop 17-ak0xx (board 8345) | AMD E2-9000e, 2 cores, 4 GB | AMD, IOMMU found (IVRS) | UEFI, Insyde F.12 | OK (USB stick) | USB xHCI 00:10.0 OK for the stick on 2026-12-22. On 2027-01-02 two USB 2 devices, one of them the stick, were not found because they were reset together ([DOS-378, #1380](https://github.com/PsychoTed/Toren-OS/issues/1380)); the fix is not tried here yet. Touchpad OK (PS/2, sends ELAN's packets; 2026-12-27, test image of [PR #1057](https://github.com/PsychoTed/Toren-OS/pull/1057)): it came up in a mode that is not a mouse's and must be reset ([DOS-300, #1056](https://github.com/PsychoTed/Toren-OS/issues/1056)) | AHCI 00:11.0, LITEONIT LCT-128M3S 119 GiB: read + GPT OK, not served. The controller has no MSI, so the driver polls ([DOS-211, #477](https://github.com/PsychoTed/Toren-OS/issues/477)) | Desktop OK | Tests pass (SVM + NPT) under KVM (2026-12-13). Runs the driver VM | 2026-12-22, a6c4d8d + the DOS-235 fix | Hardware test PASS 82/82, log saved on the stick. x87/SSE switch cost 334 cycles. IRQ latency 78 µs on average, 8.0 ms at most; 96–119 µs and 8.9–9.6 ms on 2026-12-19. IBPB costs about 36 µs per process switch ([DOS-209, #475](https://github.com/PsychoTed/Toren-OS/issues/475)). IBPB + RSB fill mitigation verified via KVM. Linux programs in C and Rust ran with `linux` from a test image on 2026-12-22 ([COMPATIBILITY](COMPATIBILITY.md#on-toren)). Built-in Wi-Fi (Realtek 8723DE) through the driver VM: joined a network from the desktop and ping worked, with the IOMMU on and off (2026-12-28). |
| Desktop | AMD Ryzen 7 5700X3D (Zen 3) | Gigabyte X570 AORUS ELITE | ? | OK when the stick is chosen as boot device in the firmware setup; the F12 one-time boot menu hangs | USB devices behind the board's USB 2.0 hubs (05e3:0608) enumerate | Hardware test lists all 7 disks: 5 SATA (AHCI) and 2 NVMe (Samsung 980 PRO, MSI M450) | ? | ? | 2026-12-20, PR #502 | Hardware test PASS 77/77. High average IRQ latency ([DOS-232, #643](https://github.com/PsychoTed/Toren-OS/issues/643)). |
| Asus Laptop | Intel i7-8750H (Coffee Lake-H), 12 threads, 32 GB | Intel + NVIDIA RTX 2060 (Turing) | UEFI | OK (an earlier ISO did not boot) | USB: xHCI 00:14.0 OK, ASUS keyboard 0b05:1866 OK. Touchpad is I2C (ELAN1200, I2C1 0x15, GSI 95): `i2c-hid-driver` from issue #334. Firmware leaves BAR0 of 00:15.0/15.1 unassigned with memory decode off (2026-12-19 hwtest log); the kernel now assigns one, and the touchpad works on its interrupt (2026-12-19) | AHCI 00:17.0 (2 KiB BAR5 granted), Seagate ST1000LX015 1 TB HDD: read + GPT (3 partitions) OK, not served | Not tested | ? | 2026-12-16, ? | Second xHCI 01:00.2 (most likely the RTX 2060's USB-C controller) fails with "unsupported register offset". |
| Asus laptop GL753VD | Intel i7-7700HQ (Kaby Lake-H) | Intel + NVIDIA GTX 1050 Mobile | ? | OK (USB stick) | Touchpad OK (ELAN1200 on I2C0, 2026-12-22, test image of [PR #731](https://github.com/PsychoTed/Toren-OS/pull/731)). Needs its 4364 KiB of ACPI NVS and its `_INI` method ([#718](https://github.com/PsychoTed/Toren-OS/issues/718)) | ? | Desktop OK | Runs the driver VM | 2026-12-28, ? | Wired network 10ec:8168 (2026-12-27) and Wi-Fi 8086:095a (Intel 7265, 2026-12-28, with the IOMMU on and off) work through the driver VM. Built-in sound plays cleanly with periods of 5 ms and more, 1.33 ms fails (2026-12-28, [DRIVER_VM](DRIVER_VM.md#listening-and-measuring)). |
| Microsoft Surface Pro 2 | Intel Core i5 (Haswell) | ? | UEFI only | OK with Secure Boot off | Touch Cover 2 (045e:07a7): keyboard and touchpad (as a mouse) work. Only one USB port; USB 2.0 hubs are supported (not tested on this machine) | AHCI 00:1f.2, HFS128G3AMNB-2200A 119 GiB: installed and boots from the disk; an encrypted install was unlocked and read with `tfs-recovery` on 2026-12-20 | Desktop OK | Runs the driver VM | 2026-12-27, ? | Install target. Wi-Fi (Marvell 88W8797 on USB) works through the driver VM since 2026-12-22. On 2026-12-27 a Linux app was installed from Flathub over it and used, from a test image in memory. Secure Boot must be turned off. Unconfirmed: the cover's keyboard stopped after idling on 2026-12-18 ([DOS-230, #641](https://github.com/PsychoTed/Toren-OS/issues/641)). |
| Raspberry Pi 5 (8 GB) | 4 × Cortex-A76 | BCM2712 + RP1 | U-Boot as UEFI | OK from an SD card, all four cores | USB keyboard + mouse OK | SD card: files stay after a restart | Desktop OK | Not on ARM | 2026-12-23 | Wired network at 1000 Mbit/s and the clock from the network work. No graphics acceleration, no installer ([AARCH64](AARCH64.md)). |

## How to report a machine

1. Boot the ISO from USB. Start with the **Toren OS** entry (Esc shows what it does as text); if it fails,
   open **More** with Enter and try **Toren OS (boot trace)**, the other boot trace entries
   (PCI off, BSP only, PS/2 off) and **Toren OS (USB off)**. For the
   shell without a desktop, use **Toren OS (text)**. If a keyboard, disk or touchpad does
   not work, boot **Log issues**: it writes the whole start to the stick by itself, and the file can be read on another
   computer. If it cannot, photograph the lines that begin with `hw`. Note which entries you tried.
2. If you reach the shell, run `hwinfo` and take one photo of the
   screen. It shows the Toren version and commit, CPU (brand, family,
   model), RAM, firmware type, security tier, ACPI, the IOMMUs and what their
   registers say they can do, the storage,
   network, USB, display and sound controllers with their PCI address, vendor:device and
   driver state (running, ended and why, crashed with vector and
   address, denied, not started), what lending a display or sound controller would take, the disk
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
   Toren uses at most 16 devices on a controller at the same time, and each hub is one of them. A hub
   may have 15 ports, and five hubs may follow each other. A device past that is not used, and
   the log says so (`no available slot`, `too deep`).

**Your disks are safe.** The normal boot entries never write to a disk
that does not already hold a Toren TFS pool: such disks are only read
(identify, partition table). Toren never formats a disk on real hardware
without an explicit installer confirmation (see
[STORAGE\_DRIVERS](STORAGE_DRIVERS.md)).

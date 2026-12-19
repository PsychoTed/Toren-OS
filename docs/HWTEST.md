# Hardware test

A bootable test image for real PCs, in the spirit of memtest: boot it on as many machines as
possible and compare the results. It finds bugs that only show on some hardware (such as a #GP
that only an AMD E2-9000e under KVM hit).

```
make img-hwtest WALLPAPER_PNG= WALLPAPER_OVERLAY=   # build/toren-x86_64-hwtest.img (USB stick)
make iso-hwtest WALLPAPER_PNG= WALLPAPER_OVERLAY=   # build/toren-x86_64-hwtest.iso (no log file)
```

Write the image to a USB stick whole (Rufus in "DD image" mode, Balena Etcher, or `dd`) and boot
from it (BIOS or UEFI; Secure Boot off, as for the normal ISO). The test saves its log on the
stick (below), so one stick can go through many machines. The ISO runs the same test but cannot
keep a log. Two boot entries:

- **Toren OS hardware test**: the run below.
- **Toren OS hardware test (USB off)**: the same without the USB host driver (`nousb`), for a
  machine where the first entry stops at USB.

## What it runs

The self-test kernel with `test=hwtest` on the boot line (`kernel/src/test.rs`):

1. The whole self-test case, exactly as `test=selftest` in CI: every self-test, then the leak,
   event, kernel stack and IPC round-trip checks.
2. The stress test (3 s on every CPU).
3. The machine's identity from SMBIOS (`kernel/src/smbios.rs`).
4. The disk drivers, as a normal boot starts them, then the shell's `hwinfo`, `lsblk`,
   `security` and `irq`. The self-test `acpi_server` puts the AML interpreter's report
   (tables, devices, I2C HID devices) in the log; on real machines it passes with any report.
5. A summary (below), and the log saved on the stick.
6. The USB keyboard and mouse driver, then the normal shell to look around.

```
==== Toren OS hardware test 0.4.0 (b3a1415194d5) ====
Machine   lenovo-thinkpad-x230-44d59820
Model     LENOVO ThinkPad X230
BIOS      ...  (SMBIOS 3.0)
Selftest  PASS  75/75
Checks    PASS  leaks, events, stacks, IPC
Stress    PASS  9 threads on 4 CPUs
Result    PASS
```

Every line also goes to the serial port; the machine-readable ones start with `TEST: `
(`TEST: hwtest result pass machine=...`).

## The log on the stick

The stick image (`make img-hwtest`) has three GPT partitions: `TOREN-TEST` (FAT32, Limine for
BIOS and UEFI and the test files), `TOREN-LOGS` (FAT32, empty) and a 1 MiB BIOS boot partition
for Limine's BIOS stage. After the summary the kernel starts the USB host driver in storage mode
(`xhci-driver storage`: Bulk-Only Transport with SCSI commands, `user/xhci-driver/src/bot.rs`),
the partition server and `fsread putlog`, which writes one file to the partition named
`TOREN-LOGS` and nowhere else:

```
TOREN-LOGS\<machine name>-<YYYYMMDD>-<HHMMSS>.txt
```

The time is the machine's RTC as the firmware keeps it (often local time, sometimes UTC). The log
holds every console and `TEST:` line from the start of the self-tests on (up to 1 MiB), without
colour codes. Each run adds a new file. If the log cannot be saved (the ISO on the stick, no
`TOREN-LOGS` partition, the "USB off" entry, a USB controller the driver does not handle), the
screen says so in red: photograph it.

The driver serves the stick only while the log is written, then stops; the keyboard driver
starts after it. In Windows the file's date shows as 1980-01-01 (the FAT writer has no wall
clock yet); the name carries the time.

## Machine name

`<maker>-<model>-<8 hex digits>`: SMBIOS type 1 (or type 2, the board) maker and product, and
the first 4 bytes of a BLAKE2s-256 hash of the system serial number, the system UUID and the
board serial number. The serial numbers and the UUID are never shown or stored, so a log can be
shared publicly. Filler text that firmware leaves in these fields ("To Be Filled By O.E.M.",
"Default string", ...) is ignored; a machine without any serial number or UUID gets
"(no serial number: not unique)" after its name.

## Disks are never written

In this boot the kernel starts the disk drivers with the argument `readonly`
(`user/disk-serve.rs`, `Access::ReadOnly`): the driver reports the disk as read-only in `INFO` and
refuses every `WRITE` itself, below the partition server and the file service. The file service
keeps its files in RAM. Nothing in this boot formats, mounts writably or repairs a disk. USB
sticks are not internal disks: the log write above is the only write, to the `TOREN-LOGS`
partition of a USB stick.

## Not yet

- A kernel panic stops the run where it happens, before the log is saved: photograph the screen.
- The log goes to the first USB stick that has a `TOREN-LOGS` partition, on the first xHCI
  controller that has one. A stick behind a USB 2.0 hub (a front panel or the back USB 2.0 ports
  of many desktop boards) works; one behind the SuperSpeed side of a USB 3 hub, and EHCI-only
  machines, are not handled.

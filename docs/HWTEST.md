# Hardware test ISO

A bootable test image for real PCs, in the spirit of memtest: boot it on as many machines as
possible and compare the results. It finds bugs that only show on some hardware (such as a #GP
that only an AMD E2-9000e under KVM hit).

```
make iso-hwtest WALLPAPER_PNG= WALLPAPER_OVERLAY=   # build/toren-x86_64-hwtest.iso
```

Write the ISO to a USB stick (Rufus in "DD image" mode, Balena Etcher, or `dd`) and boot from it
(BIOS or UEFI; Secure Boot off, as for the normal ISO). Two boot entries:

- **Toren OS hardware test**: the run below.
- **Toren OS hardware test (USB off)**: the same without the USB host driver (`nousb`), for a
  machine where the first entry stops at USB.

## What it runs

The self-test kernel with `test=hwtest` on the boot line (`kernel/src/test.rs`):

1. The whole self-test case, exactly as `test=selftest` in CI: every self-test, then the leak,
   event, kernel stack and IPC round-trip checks.
2. The stress test (3 s on every CPU).
3. The machine's identity from SMBIOS (`kernel/src/smbios.rs`).
4. The USB host driver (keyboard, mouse) and the disk drivers, as a normal boot starts them,
   then the shell's `hwinfo`, `lsblk`, `security` and `irq`.
5. A summary (below), then the normal shell to look around. Page Up scrolls back.

```
==== Toren OS hardware test 0.4.0 (b3a1415194d5) ====
Machine   lenovo-thinkpad-x230-44d59820
Model     LENOVO ThinkPad X230
BIOS      ...  (SMBIOS 3.0)
Selftest  PASS  74/74
Checks    PASS  leaks, events, stacks, IPC
Stress    PASS  9 threads on 4 CPUs
Result    PASS
```

Every line also goes to the serial port; the machine-readable ones start with `TEST: `
(`TEST: hwtest result pass machine=...`).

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
keeps its files in RAM. Nothing in this boot formats, mounts writably or repairs a disk.

## Not yet

- Saving the log to the USB stick. Needs a USB mass-storage driver (Bulk-Only Transport + SCSI)
  and a writable FAT partition on the stick, which a hybrid ISO written with `dd` does not give;
  the plan is a separate USB image (GPT + FAT32 with Limine and a `TOREN-LOGS` folder). Writes
  will only ever go to that partition of the stick the machine booted from.
- A kernel panic stops the run where it happens: photograph the screen.

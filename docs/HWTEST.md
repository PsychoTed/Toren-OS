# Hardware test

A bootable test image for real PCs, in the spirit of memtest: boot it on as many machines as
possible and compare the results. It finds bugs that only show on some hardware (such as a #GP
that only an AMD E2-9000e under KVM hit).

## Testing your PC

Thank you for helping. You need a USB stick of 256 MB or more; **everything on the stick is
erased**. The machine's own disks are never written (below).

1. Download `toren-os-hwtest-x86_64.img.gz` from the newest `hwtest-...` pre-release on the
   [releases page](https://github.com/PsychoTed/Toren-OS/releases?q=hwtest&expanded=true).
   Optionally check it: `sha256sum -c SHA256SUMS.txt` (with the file from the same release).
2. Write it to the stick **as a whole disk image**:
   - Windows: [Rufus](https://rufus.ie), pick the image (unpack the `.gz` first with 7-Zip), and
     answer **"DD image"** mode when asked (not "ISO image"). Or Balena Etcher, which reads the
     `.gz` directly.
   - Linux/macOS: `gunzip -c toren-os-hwtest-x86_64.img.gz | sudo dd of=/dev/sdX bs=4M conv=fsync`
     (`/dev/sdX` is the stick, not your disk: check with `lsblk`), or Etcher.
3. Turn Secure Boot off in the firmware settings and boot from the stick (the boot menu key is
   often F12, F11, F8 or Esc). UEFI and legacy BIOS both work. If the one-time boot menu stops
   at Limine's "Loading executable" (seen on a Gigabyte X570 board), make the stick the first
   boot device in the firmware settings instead.
4. Plug the stick, keyboard and mouse into ports on the machine itself. USB 2.0 hubs work,
   including the internal ones many desktop boards put behind their USB 2 and front-panel ports;
   a USB 3 hub, monitor or dock is used only through its USB 2 side.
5. Pick **Toren OS hardware test**. After a few minutes the summary shows `Result PASS` or
   `FAIL`, and "Log saved: TOREN-LOGS\...". If the screen stops or shows red text before that,
   photograph it. If it stops at USB, try **Toren OS hardware test (USB off)** (no log then).
6. Put the stick in another computer: it shows a drive named `TOREN-LOGS` with one `.txt` file
   per run. Send it with a
   [hardware report](https://github.com/PsychoTed/Toren-OS/issues/new?template=hardware-report.yml)
   (a GitHub account is needed). One stick can go through many PCs before you send the logs.

The log is public once posted. It holds the machine's maker, model, BIOS version, CPU, memory
size, PCI, USB and ACPI devices, disk models and sizes, and the machine name below. It holds no
serial numbers of the machine or its disks; read the file before you send it if you want to be
sure.

## Building the image

```
make img-hwtest WALLPAPER_PNG= WALLPAPER_OVERLAY=   # build/toren-x86_64-hwtest.img (USB stick)
make iso-hwtest WALLPAPER_PNG= WALLPAPER_OVERLAY=   # build/toren-x86_64-hwtest.iso (no log file)
```

The published images come from the `hwtest-release` workflow
(`.github/workflows/hwtest-release.yml`), run by hand from the Actions tab: it builds both,
boots the stick image in QEMU (the run must pass, save its log and show no disk serial number),
and makes a pre-release tagged `hwtest-<YYYYMMDD>-<commit>` with `SHA256SUMS.txt`. The images
are never committed to the repository.

Write the image to a USB stick whole (Rufus in "DD image" mode, Balena Etcher, or `dd`) and boot
from it (BIOS or UEFI; Secure Boot off, as for the normal ISO). The test saves its log on the
stick (below), so one stick can go through many machines. The ISO runs the same test but cannot
keep a log. Three boot entries:

- **Toren OS hardware test**: the run below.
- **Toren OS hardware test (USB off)**: the same without the USB host driver (`nousb`), for a
  machine where the first entry stops at USB.
- **Toren OS speed of the CPU protections**: measures for about half a minute what each way to use the two threads of a core
  costs ([ADR-0075](adr/0075-the-threads-of-a-core.md)), and what the kernel's protection against Spectre v2 (IBRS, or the barrier) and the clearing of buffers (`VERW`) cost where the processor needs
  them ([ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md)), and shows it. Photograph the screen: it saves no log. The lines with `%`
  matter, where `shared` (no protection) is 100. A computer with one thread per core has nothing to measure and says so. A processor that
  leaks between them is unprotected while it is measured.

## What it runs

The self-test kernel with `test=hwtest` on the boot line (`kernel/src/test.rs`):

1. The whole self-test case, exactly as `test=selftest` in CI: every self-test, then the leak,
   event, kernel stack and IPC round-trip checks.
2. The stress test (3 s on every CPU), then what the processor uses at rest: with `hlt`, as Toren rests, and on Intel's Core
   processors from Sandy Bridge to Comet Lake also in the deeper sleep C6 (`TEST: rest ...`, about 15 s; DOS-363). Only where the processor has an energy counter.
   Where the processor chooses its speed by itself (HWP), the IPC round trip and the rest are also measured with two preferences that want more
   speed than the firmware's (`TEST: speed_choice ...`, `rest hlt-prefer-...`, another 10 s). `TEST: cpu_speed_mhz` says how fast it ran.
3. The machine's identity from SMBIOS (`kernel/src/smbios.rs`).
4. Each AHCI and NVMe controller's driver once in `list` mode (every disk's model and size,
   no sector read), then the disk drivers as a normal boot starts them, then the shell's `hwinfo`, `lsblk`,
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
(`xhci-driver storage <n>`: Bulk-Only Transport with SCSI commands, `user/xhci-driver/src/bot.rs`),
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
starts after it. The file is dated in UTC.

## Machine name

`<maker>-<model>-<8 hex digits>`: SMBIOS type 1 (or type 2, the board) maker and product, and
the first 4 bytes of a BLAKE2s-256 hash of the system serial number, the system UUID and the
board serial number. The serial numbers and the UUID are never shown or stored, so a log can be
shared publicly. For the same reason the disk drivers print `serial="(hidden)"` in this boot
(the `readonly` argument); a normal boot and the installer show the real disk serial number. Filler text that firmware leaves in these fields ("To Be Filled By O.E.M.",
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

## Typing latency

A separate test image shows on the desktop how long each typed key takes until its letter is on the
screen:

```
make iso USER_FEATURES=gui-control-server/test-latency
```

Boot it from the stick, open the terminal, type about 50 letters at a normal pace, then photograph
the table in the lower right corner. Do the same in full screen (F11). The table covers the last 50
keys that changed the window, average and worst:

| Row | From | To |
|---|---|---|
| kernel queue to desktop | the kernel has the key | the compositor reads it |
| until the app has the key | | the terminal reads it from the compositor |
| app and shell, new frame | | the terminal hands over the frame with the letter |
| copy the frame | | the compositor has its own copy of what changed |
| draw it on the screen | | the last pixel is in the framebuffer |

It cannot see what happens before the kernel has the key (a wireless keyboard's own delay, and up to
10 ms until the kernel fetches a USB key, DOS-243) or after the framebuffer (the display's own delay;
a TV often needs its game mode). The same numbers, in microseconds, go to the serial port as
`gui-latency: <keys> <each row> <total>`.

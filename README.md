# Toren OS

**An operating system built from scratch in Rust, where a program can touch only what you give it.**

Toren has its own kernel, its own file system and its own desktop. It is not a Linux distribution, and
there is no Linux underneath. It starts on ordinary PCs from a USB stick or its own disk, and in QEMU.

> **Early prototype.** Do not use it for real data or anything that needs to be protected.
> There are bugs and known gaps, and no independent security audit has been done.

![The Toren OS desktop with a terminal, the calculator and a card game](docs/screenshot-desktop.jpg)

The desktop today, in QEMU. The same system also starts straight into a text terminal (here version 0.4):

<img src="docs/screenshot.png" alt="The Toren OS text terminal" width="640">

## Why another operating system?

On most desktop systems, a program you start can read everything you can read. Toren turns that around:

* **A program starts with nothing.** Files, devices and windows are handed out one at a time, and can be taken back.
* **Choosing a file is the permission.** The app gets the file you pick in the system's dialog, and nothing next to it.
* **The kernel is small.** Drivers, the file system and the desktop run outside it, as ordinary programs.
* **Your data is yours.** You hold the only keys to the disk, there is no back door, and a separate tool reads your files without Toren.
* **We say what is missing.** Every protection below is marked as it is, not as we wish it were.

The reasons are in [docs/DESIGN.md](docs/DESIGN.md).

## Protections

✅ works today, within the limits in the full list · 🟡 partly · ⬜ planned, not in the system yet

| | Protection | Today |
|-|-|-|
|✅|**Encrypted disk**|AES-256, unlocked with a password or a 24-word recovery key. Protects a computer that is turned off|
|✅|**File access only through you**|The system's file dialog hands out single files and folders, and a page shows and removes them|
|✅|**Secure attention key**|Ctrl+Alt+Del always reaches the real system, never an app|
|✅|**Random memory layout**|New addresses for the kernel at each boot and for programs at each start|
|✅|**No memory both writable and executable**|In the kernel and in programs. Linux programs can switch a page from one to the other|
|🟡|**Sandboxed apps**|The apps on the image run in their own boxes. Linux apps from Flathub are installed from the app library, each with folders of its own|
|🟡|**Window frame drawn by the system**|An app cannot draw or hide it, and system dialogs are marked there. It does not show an app's sandbox yet|
|🟡|**Linux programs without a Linux kernel**|They run unprivileged (ring 3) and see only the folders they are given, also those with windows and several processes. Windows programs run on top, with Wine|
|🟡|**Drivers outside the kernel**|USB and disk drivers are ordinary programs, but those that use DMA must still be trusted|
|🟡|**Linux drivers in a virtual machine**|For Wi-Fi, network cards and built-in sound. Kept away from the rest of the system where the computer has an IOMMU; without one a network card can still reach all memory, and the installer says so|
|🟡|**Barriers against CPU leaks**|Between programs, and against Meltdown on older Intel CPUs. Virtual machines never share a core with other programs at the same time, and with more than two cores web pages do not either. The kernel is not protected against all of Spectre|
|🟡|**Post-quantum cryptography**|Disk encryption uses only 256-bit symmetric keys, which no known quantum attack breaks. Signatures and network (SLH-DSA, ML-DSA, ML-KEM) are planned|
|🟡|**Verified boot and signed updates**|A running Toren installs only update files with two right signatures. Verified boot is planned for 0.8|
|⬜|**Snapshots to roll back to**|Built and tested in the file system library, not usable in Toren yet|
|🟡|**Device isolation (IOMMU)**|Intel and AMD: a device reaches only its driver's memory and sends only its own interrupt. In use on two real computers; that it stops an attack has only been tested in QEMU|

**[The full list, with the limits of each one](docs/SECURITY_MODEL.md#protections-what-exists-today)** ·
[Threat model](docs/THREAT_MODEL.md) · [Report a vulnerability](SECURITY.md)

## What you can do with it

**Works on real computers:** the desktop with movable windows, themes, a terminal, files, a calculator and a few games; a shell where commands
have both DOS and Linux names; USB keyboards and mice, SATA disks, some laptop touchpads; installing to a disk;
reading FAT, exFAT, ext4 and NTFS disks; built-in Wi-Fi on two laptops and a tablet, the ones where it has been tried; installing a Linux app from
Flathub and using it; built-in sound on one laptop, and music in Firefox; and a [Raspberry Pi 5](docs/AARCH64.md) with the desktop, files and network.

**Only tried in QEMU:** Windows programs with windows, through Wine, and their installers; sound from Windows programs; USB network adapters (CDC-ECM); writing to NVMe disks;
updating an installed Toren. The drivers of Linux for many more network cards are there, but nobody has tried them.

**Does not work yet:** graphics acceleration, a lock screen, sleep, Bluetooth, and copy and paste
between Toren's own apps. There is no web browser of our own; Chromium has run, but [is not recommended yet](docs/ROADMAP.md#left-before-daily-use).
Without a Toren disk, files live in memory and are gone at restart. The machines that have been tried are in [docs/HARDWARE.md](docs/HARDWARE.md), and what comes next is in the
[roadmap](docs/ROADMAP.md).

## Try it

The desktop is newer than the latest release (0.4), so for now you build it yourself. You need Linux, or WSL2 on
Windows; macOS should work with the Homebrew equivalents.

```sh
# 1. Rust (stable, no nightly needed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup target add x86_64-unknown-none x86_64-unknown-linux-musl aarch64-unknown-none-softfloat x86_64-pc-windows-msvc i686-pc-windows-msvc

# 2. Tools (Debian/Ubuntu)
sudo apt install qemu-system-x86 xorriso git make ovmf mtools dosfstools gdisk

# 3. Build and run. "Toren OS (text)" in the boot menu is the shell without a desktop
make run
```

`make` fetches the boot loader (Limine) the first time. The result, `build/toren-x86_64.iso`, can also be written
to a USB stick. A normal start on a real computer never writes to disks that do not belong to Toren. The menu entry "Install Toren OS", in the folder "Install or update", erases a
whole disk or uses the free space beside another system, after you type a code, in a window; "Install Toren OS (text)" does the same with commands. "Start Toren OS from the disk" can put an installed Toren first in what the computer starts. "Install Toren OS on a USB disk" does it on an external disk and leaves the disks inside the computer alone. "Set up Toren OS on this stick" turns the stick itself into a Toren that keeps its apps and files. "Update Toren OS" replaces the system on a disk that already has Toren and keeps the files.

Other ways to start it: `make run-uefi` (UEFI), `make run-serial` (in your terminal, Ctrl+A X exits) and `make test`
(the automated tests, [docs/TESTING.md](docs/TESTING.md)).

**Help test it:** there is a ready-made [hardware test image](https://github.com/PsychoTed/Toren-OS/releases?q=hwtest&expanded=true).
It never writes to the computer's own disks, takes a few minutes, and saves a log on the stick
([how to](docs/HWTEST.md)).

## Find your way

|You want to|Read|
|-|-|
|Understand why it is built this way|[DESIGN](docs/DESIGN.md), then the [decisions](docs/adr/) with their drawbacks|
|See how it fits together|[ARCHITECTURE](docs/ARCHITECTURE.md), which also has a map of every document|
|Judge the security|[SECURITY\_MODEL](docs/SECURITY_MODEL.md), [THREAT\_MODEL](docs/THREAT_MODEL.md), [CRYPTO](docs/CRYPTO.md)|
|Write an app|[apps/README](apps/README.md), [API](docs/API.md)|
|Run Linux programs|[COMPATIBILITY](docs/COMPATIBILITY.md)|
|Help out|[CONTRIBUTING](CONTRIBUTING.md)|
|See what changed|[CHANGELOG](CHANGELOG.md), and [changelog.d/](changelog.d/) for what is not released yet|

<details>
<summary><b>All shell commands</b></summary>

|DOS|Linux|Does|
|-|-|-|
|`help`, `?`|`man`|lists commands|
|`cls`|`clear`|clears the screen|
|`cd`, `chdir`|`cd \[path]`, `pwd`|goes to a folder (without a path to your home); the prompt shows where you are. Paths without a `/` in front start there|
|`dir`|`ls \[path]`|lists files (TFS, through the file service)|
|`type`|`cat`|displays a file|
||`write <path> <text>`|writes a line of text to a file (replaces it)|
|`md`|`mkdir`|creates a directory|
|`del`|`rm`, `rmdir`|removes a file or an empty directory|
||`mv <from> <to>`|renames or moves a file, replacing the target (only in the desktop's terminal window so far)|
||`lsblk`, `disks`|the disk and its partitions|
||`install \[code]`|installs Toren OS on the disk (only in the "Install Toren OS" boots; lists the disk first, erasing needs the code it shows)|
||`update \[code]`|writes the Toren OS on the USB stick to an installed disk, beside the version it has, and keeps the files (in the "Update Toren OS" boot; shows the disk and a code first). In an ordinary boot from a disk: installs the signed file `toren.update` from a USB stick|
||`hwinfo`|one-screen hardware report ([docs/HARDWARE.md](docs/HARDWARE.md))|
|`ver`|`uname \[-a]`|version, bootloader, screen|
|`mem`|`free \[-v]`|memory map from the bootloader|
|`time`, `date`|`date`|date and time in your time zone (Date and time in Settings, or `settings set locale.timezone Europe/Stockholm`), UTC until you choose one|
||`cpu`, `lscpu`|processor model, cores (hardware id, capacity, cache, what is running)|
|`echo`|`echo`|prints text|
||`whoami`, `history`||
|`keyb`|`keymap`, `loadkeys` `\[se\|us]`|keyboard layout|
||`keytest`|shows what each key sends (set-1 code, Num Lock, console key) for 30 s; Ctrl+C stops|
||`lang \[en\|sv]`|interface language|
||`locale`|shows language, keyboard, time zone|
||`theme \[list\|set <name>\|reset]`|desktop theme: `night`, `day`, `high-contrast` (applies live)|
||`settings \[list\|get\|set\|reset]`|typed settings (ADR-0028); `lang` also saves `locale.language`|
|`reboot`|`reboot`|reboots|
|`shutdown`|`poweroff`, `halt`|shuts down|
||`uptime`, `sleep <s>`|time since boot, wait|
||`security`, `sec`|which protections are active (W^X, KASLR, SMEP ...)|
||`selftest`|tests memory, heap, W^X, timer, events and JSON (only in a self-test build: `make run-selftest`)|
||`ps`, `tasklist`|processes (personality, threads, memory) and threads (process, state, CPU time, core)|
||`run \[program]`, `start`|starts a user-mode program as a new process: a boot module (`hello`, `ticker`, `elftest`, ...)|
||`linux \<program>`|runs a program that was made for Linux, a file (`/path`) or a boot module: static, x86-64 ([limits](docs/COMPATIBILITY.md#on-toren))|
||`pair`, `display`, `session`|start programs sharing an endpoint, a program that owns the screen, or a compositor with its clients (development)|
||`driver`|assigns a PCI device to a driver module, or revokes it (development)|
||`cap list \[pid]`|capabilities each process holds now: kind, rights, flags, origin|
||`irq`, `interrupts`|interrupts per core (timer, keyboard, serial port, TLB shootdown, reschedule IPI)|
||`stress \[s]`|stress tests threads on all cores (shared lock, allocations)|
||`log`, `dmesg`|the event log: what happened, and which program crashed, why and where. `log system [N\|all]`: the lines of the kernel, drivers and services, also on the desktop. `log hw on\|off`, `log hw`: what the drivers do with the hardware, step by step (on from the start; Settings can turn it off for good). `log save`: all of them in a file on a USB stick with a partition named `TOREN-LOGS` ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md))|
||`--json`|after `ver`, `mem`, `cpu`, `date`, `uptime`, `locale`, `ls`, `pools`, `security`, `acpi`, `selftest`, `ps`, `run`, `irq`, `log`: machine-readable output (`run --json` waits for the program and returns its exit status and output)|
||`pools`|memory pools|
||`acpi`|the machine's ACPI tables|
||`crash \[ud\|wx\|hhdm\|nx\|null\|stack]`|causes a fault intentionally, to see that the protections stop it (the self-test kernel has more: `yield\_locked`, `double\_free`, `bad\_order`, ...)|

Command names are case-insensitive, as in DOS.

</details>

<details>
<summary><b>What is in which folder</b></summary>

```
Makefile, limine.conf        build ISO and boot configuration (boot menu entries)
kernel/
  build.rs                   selects linker script per architecture
  linker-x86_64.ld           the kernel resides at 0xffffffff80000000
  linker-aarch64.ld
  src/main.rs                entry point (kmain) and boot banner
  src/user_shell.rs          starts the user-mode shell, restarts it, recovery screen
  src/terminal.rs            the shell's console capability (keys in, text out)
  src/limine.rs              own implementation of the Limine protocol
  src/console.rs             text console on framebuffer + serial mirroring
  src/fs.rs                  starts the storage driver and the file service
  src/panic.rs               kernel panic and CPU exceptions
  src/sync.rs                spinlocks
  src/mm/                    memory: frame (buddy), heap, stack, slab, shared objects, pool
  src/acpi.rs                ACPI tables (MADT, power, HPET)
  src/time.rs                uptime and sleep
  src/arch/mod.rs            the architecture interface
  src/arch/x86_64/           page tables, GDT/TSS, IDT, APIC, interrupts, PS/2, serial port, RTC, IOMMU
  src/arch/aarch64/          page tables, exceptions, GICv2, generic timer, PL011, PSCI, device tree
user/                        user-mode programs (boot modules): drivers (USB, disks, touchpad),
                             tfs-server/tfs-client, installer, image-decoder, GUI compositor and
                             clients, libtoren (see user/README.md)
gui/                         the GUI toolkit library (no_std, tested on the host)
tfs/                         the TFS library (no_std + alloc, tested on Linux)
linux/                       answers Linux system calls for unmodified Linux programs
tests/                       the QEMU test runner, budget and metric history
boot/selector/               the first program on a disk with Secure Boot
docs/                        all documentation
apps/                        desktop apps, the file dialog and the app library
tfs-recovery/                reads a Toren disk from Linux, Windows or macOS
```

</details>

*Impossible is just another problem to be solved.*

## License

Dual license: you choose **MIT** ([LICENSE-MIT](LICENSE-MIT)) or **Apache 2.0**
([LICENSE-APACHE](LICENSE-APACHE)). This is the same setup Rust itself uses.
Sharing is caring.

Unless explicitly stated otherwise, contributions to the project are licensed under the same two
licenses, without additional terms.

Third-party code and licenses: see [THIRD\_PARTY\_NOTICES.md](THIRD_PARTY_NOTICES.md).

Images in [assets/](assets/) (wallpaper, logo) have their own license, not MIT/Apache: see
[assets/README.md](assets/README.md). The Toren OS logo is not free to modify or reuse. The desktop picture above shows both.


# Toren OS

> **Early prototype.** Toren OS is under active development and is not yet safe for real data or daily use.

An original operating system kernel in Rust, written from scratch. No Linux underneath, no DOS.
It boots in QEMU and on some real PCs (BIOS and UEFI, from a USB stick or an installed disk) into
either a text terminal with a shell whose commands have both DOS and Linux names, or a graphical
desktop. It has its own memory management (W^X, KASLR, guard pages), SMP, user-mode processes
loaded from ELF, capabilities and IPC, shared memory, and user-mode drivers for USB keyboards and
mice (xHCI), virtio-blk and SATA (AHCI). Files live in TFS, the Toren File System, served by a
user-mode file service from a disk or from RAM. See [CHANGELOG.md](CHANGELOG.md) for what each
release added.

![Toren OS console](docs/screenshot.png)

**Help test it:** a ready-made hardware test image for USB sticks is on the
[releases page](https://github.com/PsychoTed/Toren-OS/releases?q=hwtest&expanded=true). It never
writes to the machine's own disks, saves its log on the stick, and takes a few minutes per PC.
How to run it and send the log: [docs/HWTEST.md](docs/HWTEST.md).

## What is included

**On `main`, toward 0.5 "Usable"** (not released yet; the list of fragments in
[changelog.d/](changelog.d/) becomes the 0.5 changelog, and the checklist is in
[docs/ROADMAP.md](docs/ROADMAP.md#05-usable-checklist)):

* **Capabilities and IPC**: per-process capability tables with rights, derivation and revocation,
synchronous endpoints, notifications, one wait for many endpoints, and `cap list`
([CAPABILITIES.md](docs/CAPABILITIES.md), [IPC.md](docs/IPC.md)). ABI 0.25 with 37 syscalls
([ABI.md](docs/ABI.md))
* **Programs from boot modules**: static ELF programs, shared memory objects with revocation,
display, input, PCI device and power capabilities
* **User-mode drivers** on the driver ABI ([ADR-0026](docs/adr/0026-user-space-driver-abi.md)): PCI, MMIO,
DMA and MSI/MSI-X capabilities; `xhci-driver` (USB keyboard and mouse, boot and report protocol),
`virtio-blk-driver`, `ahci-driver` (SATA) and `nvme-driver`. A driver that crashes is reported, the kernel lives on
* **TFS on disk**: `tfs-server` mounts TFS from a GPT partition on a virtio-blk or AHCI disk
(block IPC, [STORAGE\_DRIVERS.md](docs/STORAGE_DRIVERS.md)), or from RAM when there is no Toren disk.
Disks without Toren TFS are only read, never formatted. Not encrypted yet (0.6)
* **Installer, first step**: the boot entry "Install Toren OS" can install to a whole disk after a
four-character code shown with the disk is typed ([INSTALLER.md](docs/INSTALLER.md)). The install is unencrypted, a test install
* **Graphical desktop** ("Toren OS (GUI)"): compositor and toolkit in user mode, wallpaper, panel with
clock, Apps menu (launcher), terminal window, windows that can be moved, resized, minimized and
closed, Alt+Tab, a secure attention key (Ctrl+Alt+Del / Super+Esc) with a trusted view, and power off
and restart ([GUI.md](docs/GUI.md), [ADR-0019](docs/adr/0019-gui-in-user-mode.md))
* **Power off and restart** through ACPI after files and drivers have stopped (`shutdown`, `reboot`)
* **Hardware reports**: `hwinfo` shows one screen to photograph for [HARDWARE.md](docs/HARDWARE.md)
* **Kernel random generator**: BLAKE2s-seeded ChaCha20 over RDSEED/RDRAND and timing jitter, `random_fill`
for programs; TFS salts and UUIDs come from it (TFS-026)
* **Desktop settings** ([service](user/README.md#desktop-settings-service), [themes](docs/THEMES.md)):
the settings service validates changes, saves them atomically and notifies the desktop and apps.
Bundled themes and individual colour overrides apply live.
* `make test`: 89 QEMU cases and 75 self-tests, plus GUI checks against QEMU screen dumps. The release kernel is 568 KiB (soft limit 512, hard
640; the growth is explained in the changelog fragments)

**New in 0.4** (details in [CHANGELOG.md](CHANGELOG.md), [docs/ABI.md](docs/ABI.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)):

* **User mode (ring 3)**: programs run in their own address spaces with ABI 0.2 (10 syscalls:
`exit`, `yield`, `debug_write`, `mem_map`/`mem_unmap`, threads, `clock_get`, per-thread FS/GS base).
A fault in a program ends that program, never the kernel
* **Hardening for the boundary**: per-CPU TSS with IST stacks (double fault, NMI, machine check),
SMEP/SMAP, FSGSBASE off, W^X for user memory, user pointers copied only under the address space's lock
* **Prepared for Linux compatibility** (ADR-0017): a personality per process (only native runs now)
and a reserved GDT slot for 32-bit code
* **`run`** starts a program (for example the demos `hello` and `ticker`) as a process, and **`ps`** lists processes
* `make test`: 27 cases and 51 self-tests; the CI timeout at 20 cores was a real cost (one TLB
shootdown per page when freeing a stack), now halved
* The kernel is 316 KiB (soft limit 300, hard 384; the growth is explained in the changelog)

**New in 0.3** (details in [CHANGELOG.md](CHANGELOG.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)):

* **Multiple cores (SMP)**, up to 16, with kernel threads and a shared scheduler. Cores beyond 16
are parked. Page tables, locks and TLB shootdowns are built for concurrent use
* **Automated tests**: `make test` boots 18 cases in QEMU (BIOS and UEFI, 1–20 cores), with 26
self-tests, induced crashes, leak and event checks. Runs in CI on every pull request
* **Resource budget and metric history**: kernel size (soft limit 230 KiB, hard 256 KiB), idle
RAM, per core and per thread are measured in every test run. `make metrics` shows progression
* The kernel shrank from 336 to 216 KiB (the console moved to the heap), and bootloader memory
is reclaimed (approx. 3 MiB in QEMU)
* Slab caches for small objects, structured event codes (`log`) and `--json` on 14 commands
* New commands: `ps`, `irq`, `stress`, `log`, `cpu` with cores and topology

**New in 0.2** (details in [docs/MEMORY.md](docs/MEMORY.md)):

* Buddy allocator for physical memory, own page tables, heap in the kernel (`Box`, `Vec`, `String`)
* **W^X** across the entire kernel, both per mapping and per physical page (no writable aliases to kernel code),
verified by an audit of all page tables (`security`, `selftest`). See ADR-0015
* **KASLR**: the kernel lands at a new randomized address on every boot
* Guard pages below stacks and before the heap, zeroing of memory, SMEP/SMAP/UMIP where the CPU has them
* JIT memory via double mapping, so emulators and JIT engines work despite W^X
* Interrupts: APIC timer (100 Hz), keyboard and serial port. The CPU sleeps when nothing happens
* New commands: `security`, `selftest`, `pools`, `acpi`, `uptime`, `sleep`, `crash wx|hhdm|nx|null|stack`

**From earlier:**

* Boots via **Limine 11** (BIOS + UEFI) on x86\_64
* Graphical text console (1280x800 in QEMU) with the Noto Sans Mono font, åäö work
* **Multilingual**: English by default, Swedish as an optional locale (`lang en` / `lang sv`).
Language and keyboard layout are separate settings and are set on the boot line in `limine.conf`
(`lang=sv keymap=se`). The boot menu starts English by default and has a Swedish option
("Toren OS (svenska)"). See `docs/DESIGN.md`.
* PS/2 keyboard with Swedish and US layout (`keymap se` / `keymap us`)
* Serial console (COM1) mirrors everything, and accepts input: `make run-serial`
* Fault screen for CPU exceptions instead of silent reboot (`crash` tests it)
* Shell with line editing, history (up/down arrows), Tab completion, Ctrl+C, Ctrl+L; console scrollback (PgUp/PgDn or Shift+PgUp/PgDn; keypad 9/3 with Num Lock off) and freeze (Pause/Scroll Lock)
* Architecture layer: everything CPU-specific lives in `kernel/src/arch/<arch>/`. aarch64 boots in QEMU to the recovery screen, without programs yet ([docs/AARCH64.md](docs/AARCH64.md))

## Commands

|DOS|Linux|Does|
|-|-|-|
|`help`, `?`|`man`|lists commands|
|`cls`|`clear`|clears the screen|
|`dir`|`ls \[path]`|lists files (TFS, through the file service)|
|`type`|`cat`|displays a file|
||`write <path> <text>`|writes a line of text to a file (replaces it)|
|`md`|`mkdir`|creates a directory|
|`del`|`rm`, `rmdir`|removes a file or an empty directory|
||`mv <from> <to>`|renames or moves a file, replacing the target (only in the desktop's terminal window so far)|
||`lsblk`, `disks`|the disk and its partitions|
||`install \[model]`|installs Toren OS on the disk (only in the "Install Toren OS" boot; lists the disk first, erasing needs the model typed)|
||`hwinfo`|one-screen hardware report ([docs/HARDWARE.md](docs/HARDWARE.md))|
|`ver`|`uname \[-a]`|version, bootloader, screen|
|`mem`|`free \[-v]`|memory map from the bootloader|
|`time`, `date`|`date`|date and time from RTC (UTC)|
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
||`selftest`|tests memory, heap, JIT, W^X, timer, events and JSON (only in a self-test build: `make run-selftest`)|
||`ps`, `tasklist`|processes (personality, threads, memory) and threads (process, state, CPU time, core)|
||`run \[program]`, `start`|starts a user-mode program as a new process: a boot module (`hello`, `ticker`, `elftest`, ...)|
||`linux \<program>`|runs a program that was made for Linux, a file (`/path`) or a boot module: static, x86-64 ([limits](docs/COMPATIBILITY.md#on-toren))|
||`pair`, `display`, `session`|start programs sharing an endpoint, a program that owns the screen, or a compositor with its clients (development)|
||`driver`|assigns a PCI device to a driver module, or revokes it (development)|
||`cap list \[pid]`|capabilities each process holds now: kind, rights, flags, origin|
||`irq`, `interrupts`|interrupts per core (timer, keyboard, serial port, TLB shootdown, reschedule IPI)|
||`stress \[s]`|stress tests threads on all cores (shared lock, allocations)|
||`log`, `dmesg`|the event log (structured events with stable IDs)|
||`--json`|after `ver`, `mem`, `cpu`, `date`, `uptime`, `locale`, `ls`, `pools`, `security`, `acpi`, `selftest`, `ps`, `run`, `irq`, `log`: machine-readable output (`run --json` waits for the program and returns its exit status and output)|
||`pools`|memory pools|
||`acpi`|the machine's ACPI tables|
||`crash \[ud\|wx\|hhdm\|nx\|null\|stack]`|causes a fault intentionally, to see that the protections stop it (the self-test kernel has more: `yield\_locked`, `double\_free`, `bad\_order`, ...)|

Command names are case-insensitive, as in DOS.

## Building and running

Requires Linux (or WSL2 on Windows, or macOS with the Homebrew equivalents).

```sh
# 1. Rust (stable, no nightly needed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup target add x86\_64-unknown-none aarch64-unknown-none-softfloat

# 2. Tools (Debian/Ubuntu)
sudo apt install qemu-system-x86 xorriso git make ovmf mtools dosfstools gdisk

# 3. Build and run
make run          # QEMU window, BIOS boot
make run-uefi     # QEMU window, UEFI boot (OVMF)
make run-serial   # no graphics: your terminal becomes the system console (Ctrl+A X exits)
make check-arm    # checks that the kernel compiles for aarch64
make test-arm     # boots it in QEMU (qemu-system-arm, qemu-efi-aarch64, docs/AARCH64.md)
make test         # automated tests in QEMU, BIOS + UEFI (docs/TESTING.md)
```

`make` fetches Limine's prebuilt binaries (branch `v11.x-binary`) to `vendor/limine` the first time.
The ISO file ends up in `build/toren-x86\_64.iso` and can also be booted in VirtualBox/VMware
or written to a USB drive. A few real PCs boot it (see [docs/HARDWARE.md](docs/HARDWARE.md));
please report yours there. The installer needs `make esp-image` (mtools, dosfstools).

## Structure

```
Makefile, limine.conf        build ISO and boot configuration (boot menu entries)
kernel/
  build.rs                   selects linker script per architecture
  linker-x86\_64.ld           the kernel resides at 0xffffffff80000000
  linker-aarch64.ld
  src/main.rs                entry point (kmain) and boot banner
  src/user_shell.rs          starts the user-mode shell, restarts it, recovery screen
  src/terminal.rs            the shell's console capability (keys in, text out)
  src/limine.rs              own implementation of the Limine protocol
  src/console.rs             text console on framebuffer + serial mirroring
  src/fs.rs                  starts the storage driver and the file service
  src/panic.rs               kernel panic and CPU exceptions
  src/sync.rs                spinlocks
  src/mm/                    memory: frame (buddy), heap, stack, jit, pool
  src/acpi.rs                ACPI tables (MADT, IOMMU detection)
  src/time.rs                uptime and sleep
  src/arch/mod.rs            the architecture interface
  src/arch/x86\_64/           page tables, GDT/TSS, IDT, APIC, interrupts, PS/2, serial port, RTC
  src/arch/aarch64/          page tables, exceptions, GICv2, generic timer, PL011, PSCI, device tree
user/                        user-mode programs (boot modules): drivers (xhci, virtio-blk, ahci),
                             tfs-server/tfs-client, installer, image-decoder, GUI compositor and
                             clients, libtoren (see user/README.md)
gui/                         the GUI toolkit library (no_std, tested on the host)
tfs/                         the TFS library (no_std + alloc, tested on Linux)
linux/                       answers Linux system calls for unmodified Linux programs (not used on Toren yet)
tests/                       the QEMU test runner, budget and metric history
docs/                        all documentation, see below
```

## Documentation

Documentation is sufficient for now: focus is back on the code. Open questions in the documents are addressed when
the respective milestone begins.

Start with [docs/DESIGN.md](docs/DESIGN.md) (why) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
(how, with a map of all documents). The roadmap exists only in [docs/ROADMAP.md](docs/ROADMAP.md).

|Document|Contents|
|-|-|
|[DESIGN](docs/DESIGN.md)|Principles 1–7 and why|
|[ARCHITECTURE](docs/ARCHITECTURE.md)|Overview and document map|
|[ROADMAP](docs/ROADMAP.md)|Roadmap|
|[SECURITY\_MODEL](docs/SECURITY_MODEL.md), [THREAT\_MODEL](docs/THREAT_MODEL.md)|Guarantees, boundaries and threat model|
|[CAPABILITIES](docs/CAPABILITIES.md), [IPC](docs/IPC.md), [ABI](docs/ABI.md)|Capabilities, communication, interface to the kernel|
|[MEMORY](docs/MEMORY.md)|Memory and interrupts: built in 0.2 and target state|
|[TFS](docs/TFS.md), [CRYPTO](docs/CRYPTO.md), [BOOT](docs/BOOT.md)|Filesystem, cryptography, boot chain|
|[IDENTITY](docs/IDENTITY.md), [COMPATIBILITY](docs/COMPATIBILITY.md)|Ownership, Linux/Wine/emulators|
|[GUI](docs/GUI.md)|Desktop environment (long-term concept; what is built is in the ADRs)|
|[API](docs/API.md)|The app-facing Rust API and what exists of it|
|[APPS](docs/APPS.md)|Planned apps in priority order, what each needs first, the Linux app library|
|[STORAGE\_DRIVERS](docs/STORAGE_DRIVERS.md), [INSTALLER](docs/INSTALLER.md), [FOREIGN\_FS](docs/FOREIGN_FS.md)|Disk drivers, block IPC, partitions; the installer; reading FAT, exFAT, ext4 and NTFS|
|[BARE\_METAL](docs/BARE_METAL.md)|Bring-up notes for real hardware|
|[HARDWARE](docs/HARDWARE.md)|Hardware compatibility list and how to report a machine|
|[HWTEST](docs/HWTEST.md)|The hardware test image: download, run, send the log|
|[HARDWARE\_PORTABILITY](docs/HARDWARE_PORTABILITY.md)|Assumptions about hardware that the code must not bake in|
|[TESTING](docs/TESTING.md)|Verification|
|[adr/](docs/adr/)|Decisions with alternatives and drawbacks|
|[CHANGELOG](CHANGELOG.md), [SECURITY](SECURITY.md), [CONTRIBUTING](CONTRIBUTING.md), [THIRD\_PARTY\_NOTICES](THIRD_PARTY_NOTICES.md)||

## Honest limitations

Toren OS is an early prototype. Do not use it for real data.

* A disk installed with this version is encrypted unless you choose otherwise (a 24-word recovery key and a password, asked
at every start in text mode), but a disk installed with 0.5 is **not encrypted**: reinstall it.
There is no network driver yet. The NVMe driver reads and writes in QEMU; on real hardware it has only
listed disks so far. Without a Toren disk the files live in RAM and are lost at restart.
The programs `run` can start are boot modules or baked into the kernel.
* Capabilities and IPC exist, but the PS/2 input path still runs in the kernel, and the guarantees in [docs/SECURITY\_MODEL.md](docs/SECURITY_MODEL.md) do not fully
apply yet.
* No IOMMU use yet: every machine runs in the **Basic** security tier, where DMA-capable drivers are
trusted (`security` says why).
* The desktop is minimal: CPU rendering on the firmware framebuffer, few apps beyond the terminal.
* No floating point or SIMD in programs yet (disabled until it is saved per thread), and memory only
at fixed addresses.
* At most 16 cores, with one shared run queue and one scheduler lock. No PCID: every switch between
address spaces flushes the TLB.
* The triple fault seen a few times in CI in the `ap-alloc-fail` case is not explained yet.
* Tested mostly in QEMU; a handful of real machines are listed in [docs/HARDWARE.md](docs/HARDWARE.md).
* KASLR falls back to TSC if the CPU lacks RDRAND, which is weak randomness.
* aarch64 boots in QEMU only: one core, no user mode, so no shell. Not yet on a Raspberry Pi.

## License

Dual license: you choose **MIT** ([LICENSE-MIT](LICENSE-MIT)) or **Apache 2.0**
([LICENSE-APACHE](LICENSE-APACHE)). This is the same setup Rust itself uses.
Sharing is caring.

Unless explicitly stated otherwise, contributions to the project are licensed under the same two
licenses, without additional terms.

Third-party code and licenses: see [THIRD\_PARTY\_NOTICES.md](THIRD_PARTY_NOTICES.md).

Images in [assets/](assets/) (wallpaper, logo) have their own license, not MIT/Apache: see
[assets/README.md](assets/README.md). The Toren OS logo is not free to modify or reuse.


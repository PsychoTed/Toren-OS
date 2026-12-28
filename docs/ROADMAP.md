# Roadmap

The single roadmap. DESIGN.md and ARCHITECTURE.md refer here. The order is revised after the
external review in December 2026: security foundations and tests before features, and the filesystem
is developed separately.

**The documentation is sufficient for now (2026-12-08).** Two external reviews have not found any
fundamental architectural issues. Focus returns to the code. Open questions in the documents are addressed when
the respective milestone begins, not in advance.

Rule: a milestone is complete when its tests exist and pass in QEMU (see [TESTING.md](TESTING.md)),
not when the code "works on my machine".

## Kernel track

The release-kernel image budget is 512 KiB soft and 640 KiB hard during driver
ABI work (`tests/budget.txt`). The release kernel is 568 KiB on `main` (2026-12-17, CI measurement), over the soft
limit with each step explained in its changelog fragment; a size review follows AHCI and the
desktop. Safety and performance take precedence over size.

The order was revised in December 2026 toward a usable system first: a bootable system with a
graphical session by 2027-01-01, so apps can be built in parallel with the rest of the system.
Status reflects what is merged on `main`, not what is planned.

|Version|Content|Status|
|-|-|-|
|0.1|Boot (BIOS + UEFI via Limine), text console, keyboard, shell, fault screen|✅|
|0.1.1|Multilingual interface (en, sv), language and keyboard as separate settings|✅|
|0.2|Buddy allocator, own page tables, W^X, KASLR, guard pages, heap, JIT memory, APIC interrupts and timer. See [MEMORY.md](MEMORY.md)|✅|
|0.3|**Automated QEMU tests** (BIOS + UEFI, `selftest` with outcome via `isa-debug-exit`), kernel threads and simple scheduler, multiple cores (SMP), reclaim bootloader memory, slab caches, structured event codes and `--json` in the shell, resource budget in the tests (kernel size and idle RAM are measured and compared with the previous version)|✅|
|0.4|User mode (ring 3), own address spaces per process, minimal syscalls, ABI v0 ([ABI.md](ABI.md))|✅|
|0.5 "Usable"|**Target 2027-01-01.** Usable means two things: (a) TFS mounted from a real disk through a user-mode storage driver (virtio-blk in QEMU, AHCI on real hardware) and (b) a minimal desktop. Runs on the test machines (ThinkPad, AMD laptop, Asus) booted from USB. Delivered so far and what remains: see [0.5 "Usable" checklist](#05-usable-checklist)|in progress|
|0.6 "Own disk"|NVMe user-mode driver on the same driver ABI (reads and writes, installs onto NVMe; discard and a real-hardware test left). TFS encryption, key hierarchy and recovery key shown at installation (in progress: encrypted installs with a 24-word recovery key and a password, unlocked in text mode at boot; Standard and Vault Lock and TPM unlock later). Encrypted fixed installation on the Surface Pro 2, the first dedicated Toren machine (an unencrypted test install works since 0.5). The partition layer runs in its own process, `part-server`, without a DMA grant, and the partition table is locked outside the install boot (done, DOS-180, #317). The installer writes a GPT (EFI system partition + TFS) through a user-mode partition layer that recognizes foreign partitions and never touches them without explicit confirmation ([STORAGE_DRIVERS.md](STORAGE_DRIVERS.md), plan in [INSTALLER.md](INSTALLER.md)). **Release gate:** TFS measured on a real SSD and HDD before release: space efficiency, write amplification and performance (no lost or unavailable space, no needless wear); the open questions in [TFS.md](TFS.md) "Disk-backed pools (0.6)" answered or deferred with a reason||
|0.7 "Apps"|Stable toolkit API for apps, the first apps ([APPS.md](APPS.md)), Rhai in user mode with resource limits (started: `rhai <file>` in the shell runs a script in its own process with no capabilities and fixed limits, [ADR-0040](adr/0040-rhai-script-runner.md), reference [RHAI_API.md](RHAI_API.md); the GUI binding follows the frozen toolkit API)|in progress|
|0.8 "Secure update"|Verified boot, signed updates, A/B with installed/confirmed/minimum version, anti-rollback, signed crypto policy, recovery mode ([BOOT.md](BOOT.md), [CRYPTO.md](CRYPTO.md))||
|0.9|Networking that works from the ISO ([ADR-0032](adr/0032-network-stack-and-browser-track.md), plan in [NETWORK.md](NETWORK.md); started early, 2026-12-22): `net-service` in user mode (smoltcp, DHCP, DNS, sockets over IPC, network as a capability), a phone or adapter by USB cable (CDC-ECM/NCM) as the fallback, `virtio-net`. Wi-Fi and most cards come with the driver VM, the main route ([DRIVER_VM.md](DRIVER_VM.md)). TLS (rustls, hybrid PQ) in the program, not in the service||
|0.10|aarch64 in QEMU `virt`, then Raspberry Pi 5 (V3D graphics). Started early, 2026-12-22, beside the x86 work: the shell and the desktop run in QEMU, with USB ([AARCH64.md](AARCH64.md))||
|0.11|Audio (ADR-0018): Toren Audio Service, USB Audio Class 2, USB MIDI, exclusive channel access, shared buffers. Requirement: missed deadlines are measured with 64 samples at 48 kHz on real hardware||
|later, before the browser|Protection between two threads of the same core (SMT), DOS-267, [#858](https://github.com/PsychoTed/Toren-OS/issues/858): find out which CPUs are siblings, then a setting for one thread per core (the only full protection on CPUs open to MDS), then core scheduling, so that programs that do not trust each other never share a core at the same time. **Required before a browser runs foreign code**||
|later|Browser ([ADR-0032](adr/0032-network-stack-and-browser-track.md)): one content process per site holding only a fetch endpoint and a surface. Stage 1 in pure Rust (Blitz + `vello_cpu`, Boa for JavaScript; needs 0.9 and the Rust `std` target, [ADR-0029](adr/0029-app-facing-rust-api.md)), stage 2 Servo (also needs mlibc and a C++ toolchain for SpiderMonkey)||
|later, after Chromium's lock ([ADR-0063](adr/0063-confining-chromiums-processes.md))|**Protection against browser fingerprints:** web pages recognize a computer by many small values together. A program for Linux gets most of them from Toren's library, so every Toren computer can give the same common ones: number of processors, memory, fonts, screen size and scale, time zone, language, name of the graphics card. An ADR first. It has to weigh: (1) the same values for all, as [Tor Browser](https://support.torproject.org/anti-fingerprinting/) does with few choices for each, against small random differences for each site and session, as [Brave](https://github.com/brave/brave-browser/wiki/Fingerprinting-Protections) does; (2) values that are common outside Toren, not only equal on Toren, because Toren has few users and a rare combination is itself a mark; (3) values that do not fit each other, or how fast the computer really is, which gives the pretence away; (4) what the user loses, such as the right time zone and speed on many processors. Not covered: the IP address, cookies, and how Chromium itself draws, computes and talks to servers. Measured before and after on test sites such as EFF's [Cover Your Tracks](https://coveryourtracks.eff.org/about), which compares with its own recent visitors||
|later|Linux compatibility (start with a statically linked program; user-space ASLR, [#637](https://github.com/PsychoTed/Toren-OS/issues/637), had to come first and is done; the checked-arithmetic lint, [#640](https://github.com/PsychoTed/Toren-OS/issues/640), is planned before it) and Proton, advanced graphics, Wine, ASIO bridge for Wine (ADR-0018), bundled emulators||

### 0.5 "Usable" checklist

0.5 is usable as a system, not yet rich in content: there are few apps beyond the terminal until
0.7 "Apps". That is deliberate.

Delivered on `main`:

* Boot menu with a choice of terminal or graphical session ("Toren OS (GUI)").
* USB keyboard and mouse through the user-mode xHCI/HID driver.
* Compositor and toolkit in user mode ([GUI.md](GUI.md)), multiple clients, title bars and close.
* TFS in RAM through the user-mode `tfs-server`, with rollback of failed commits.
* User-mode virtio-blk driver ([STORAGE_DRIVERS.md](STORAGE_DRIVERS.md)).
* Block IPC between `tfs-server` and the storage driver: TFS is mounted from a virtio-blk disk in
  QEMU and persists across reboots.
* Terminal window in the graphical session, running file commands through TFS.
* MSI-X for virtio-blk (DOS-168): the driver sleeps on an interrupt instead of polling.
* AHCI (SATA) user-mode driver: TFS is served from a SATA disk on real hardware; disks without a
  Toren TFS partition are only read. GPT partition layer and `lsblk`.
* Installer mode A: the "Install Toren OS" boot entry installs to a whole disk after the model is
  typed (unencrypted test install, [INSTALLER.md](INSTALLER.md)). Verified on the Surface Pro 2.
* Minimal desktop: wallpaper and logo, panel with a wall-clock (RTC) clock, Apps menu (launcher)
  that starts the terminal, windows that can be moved, resized, minimized, restored and closed,
  Alt+Tab, and power off and restart from the Apps menu and the secure attention view.
* Power off and restart through ACPI after the file service and drivers have stopped.
* The shell runs in user mode (`shell` boot module) with its English and Swedish texts; the kernel
  has no shell or translation table left, only English messages, and shows a recovery screen
  (Enter, R, S) if the shell keeps failing. Kernel 588 -> 504 KiB.
* `hwinfo` hardware report for [HARDWARE.md](HARDWARE.md).
* Kernel random generator and `random_fill` (TFS-026): TFS salts and UUIDs no longer come from
  RDRAND mixed with the clock.
* Settings plumbing for [ADR-0028](adr/0028-settings-storage-and-themes.md): private settings directories
  in the file service, atomic rename (`mv`), and the kernel starts a `settings-server` module when the
  ISO has one.
* Power off and restart verified on the Surface Pro 2 (#348, 2026-12-18).
* The settings service ([ADR-0028](adr/0028-settings-storage-and-themes.md), Decided): typed settings,
  the desktop layout, three bundled themes applied live (`theme set day`), `theme`/`settings` in the
  shell and the GUI terminal, and `toren/boot.conf` (language, keyboard layout) written by the
  installer and read before the unlock prompt.

Remaining (known open items, 2026-12-18):

* Kernel size review (see the budget above): back under the 512 KiB soft limit with the shell
  in user mode; the rest of the review is open.

### Already delivered beyond 0.4

Merged on `main` after the 0.4 release, but not yet released as a version:

* Capability system, IPC, notifications and `cap list` ([CAPABILITIES.md](CAPABILITIES.md), [IPC.md](IPC.md)).
* ELF loader, shared memory objects with revocation, display and input session capabilities.
* Driver ABI ([ADR-0026](adr/0026-user-space-driver-abi.md)): PCI, MMIO, DMA and MSI capabilities;
  user-mode xHCI driver with HID boot keyboard. Works in QEMU and on some real hardware; bring-up on
  all test machines is still in progress.
* GUI prototype in user mode: compositor with multiple clients, shared pixel buffers, title bars,
  close and resize protocol, secure attention key detector ([ADR-0025](adr/0025-secure-attention-key-and-display-path.md)).
* Hypervisor prototype (parallel track below).

### Moved, not yet done

These items from the old 0.5 and 0.6 are still open and are scheduled when they are needed:
per-process capability budget, IOMMU (USB input runs in Basic mode until then), and the
real-time work from ADR-0018 (scheduling classes, priority inheritance, one-shot timers,
affinity, locked memory), which must land before audio.

## Parallel tracks (outside the kernel, can be done at any time)

|Track|Content|Requirement before use in the kernel track|
|-|-|-|
|**The TFS library**|Separate crate (`no\_std` + `alloc`, with `std` mode for Linux). The format according to [TFS.md](TFS.md) with authentication tags, key generations, nonces and transactions **from the first writable version**|Fuzzing, simulated power losses, millions of random operations on Linux|
|**tfs-recovery**|Standalone tool for Linux, Windows and macOS that reads a volume with the recovery key|Finished and tested before 0.6 is released. No encrypted user data without working recovery. In progress ([tfs-recovery/](../tfs-recovery/README.md)): finds the pool, unlocks it, `info`, `ls` and `cp`; CI builds binaries for Linux, Windows and macOS, and the `install-virtio`/`install-ahci` cases read the installer's encrypted disk with it (password and recovery key). A real encrypted disk was read on Linux (Surface Pro 2, 2026-12-20). Left: a run on a real disk on Windows and macOS ([#650](https://github.com/PsychoTed/Toren-OS/issues/650))|
|**Crypto format and signing tools**|Key packages, manifest format, `dsign` tool ([CRYPTO.md](CRYPTO.md))|Test vectors, audited libraries|
|**Linux personality** ([ADR-0042](adr/0042-linux-personality-library-and-process.md))|Library [`linux/`](../linux/README.md) that answers Linux system calls, tested with real programs on ordinary Linux. Unmodified programs from Ubuntu work there: BusyBox, Bash, coreutils, Perl, Python, also with threads and `asyncio`. On Toren, static programs with one thread run (`linux` in the shell)|The kernel items in [COMPATIBILITY.md](COMPATIBILITY.md), next `mem_protect`, faults and sleeping threads|
|**aarch64**|`make check-arm` in every test run and `make test-arm` in CI, so the architecture layer does not rot|Runs automatically|
|**Hypervisor prototype** ([ADR-0021](adr/0021-hypervisor-prototype.md))|`hypervisor` feature (on by default since 2026-12-23, for the driver VM) with x86_vcpu: minimal guest, host timer and FPU isolation, no leaks. Proven on Intel hardware; AMD and full XSAVE open|Runs on real hardware (CI cannot run nested VMX), code reviewed, `THIRD_PARTY_NOTICES.md` complete before merge|

## Investigations before a milestone

|Investigation|Before|Questions|
|-|-|-|
|**GPU strategy** ([ADR-0017](adr/0017-personalities-and-abi-preparations.md))|0.10 (Pi 5) and Linux compatibility. 0.5 uses the firmware framebuffer with CPU rendering|Own drivers, ported drivers (LinuxKPI-like), Magma, Linux-based driver domain, virtio-gpu as first platform. Fixed already: the system owns the primary display ([ADR-0022](adr/0022-driver-strategy.md)). Proposed in [ADR-0071](adr/0071-graphics-sound-and-other-devices.md), not decided|
|**Driver VM** ([ADR-0022](adr/0022-driver-strategy.md), plan in [DRIVER_VM.md](DRIVER_VM.md))|Moved forward 2026-12-22: the main route to network cards. Steps 1–4 (Linux boots in the guest) before IOMMU|ABI for VMs and virtual CPUs (own ADR), VMM for a Linux guest, kernel size budget. IOMMU and the first PCIe card come after USB devices. Not a release requirement until proven on real hardware|
|**Audio** ([ADR-0018](adr/0018-realtime-and-audio.md))|0.11|Ableton Live and plugins in current Wine, the ASIO interface and its license, reusable UAC2 and MIDI drivers, clock domains with multiple sound cards|

## Open questions

* Before 1.0: is the hardware log still on from the start? It is while Toren is in development
  ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
* Which display path does 0.5 need on each test machine: is the firmware framebuffer (GOP) enough
  everywhere, or does some machine need a fallback?
* How much of the toolkit API in 0.7 must be frozen before the first outside apps are written?
  Proposed in [ADR-0033](adr/0033-app-toolkit-api.md): SemVer `0.7.x` keeps the listed surface
  unbroken; 1.0 only after three real apps, one built only from the public docs (or by an outside
  contributor), with every doc gap it hit fixed first.

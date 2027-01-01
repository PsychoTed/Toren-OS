# Roadmap

The single roadmap. DESIGN.md and ARCHITECTURE.md refer here. The order is revised after the
external review in December 2026: security foundations and tests before features, and the filesystem
is developed separately.

**The documentation is sufficient for now (2026-12-08).** Two external reviews have not found any
fundamental architectural issues. Focus returns to the code. Open questions in the documents are addressed when
the respective milestone begins, not in advance.

Rule: a milestone is complete when its tests exist and pass in QEMU (see [TESTING.md](TESTING.md)),
not when the code "works on my machine".

## Where we are (2026-12-29)

0.4 is the latest release (2026-12-10). Since then 753 pull requests have been merged, and none of it is in a release yet. The work has
not followed the order of the versions: 0.5 is close to done, and large parts of 0.7 to 0.11 and of "later" are already on `main`.

* **Real computer**: somebody has seen it work on one. The machines are in [HARDWARE.md](HARDWARE.md).
* **QEMU only**: built and tested, but not recorded as tried on a real computer.

|Version|Real computer|QEMU only|Left|
|-|-|-|-|
|0.5 "Usable"|Start from USB, TFS on a SATA disk, the desktop, installation|Update from a stick, installation on a USB disk|A recorded start directly on the ThinkPad, and the release|
|0.6 "Own disk"|Encrypted installation (Surface Pro 2), its disk read with `tfs-recovery` on Linux. NVMe disks are found|Writing to and installing on NVMe|**The release gate** (TFS measured on a real SSD and hard drive), discard, writing to a real NVMe disk, [#650](https://github.com/PsychoTed/Toren-OS/issues/650). Later: Standard and Vault Lock, TPM|
|0.7 "Apps"|The toolkit and apps built with it|Some of the newer apps|A stable toolkit API, a native text editor, a clipboard for Toren's own apps, Rhai with windows|
|0.8 "Secure update"||Two system slots with a trial start, signed update files, Secure Boot with the owner's own key|The owner's update key (until then every update file is refused), updates over the network, verified boot, automatic return, anti-rollback, recovery mode, signed crypto policy|
|0.9 Network|Built-in Wi-Fi on three computers, a wired card, apps from Flathub over HTTPS|USB network adapters|IPv6, NCM and phones, `virtio-net`, reviewed TLS cryptography ([#857](https://github.com/PsychoTed/Toren-OS/issues/857))|
|0.10 ARM|Raspberry Pi 5: shell, desktop, USB, SD card, network, clock|Up to 8 cores|Graphics (V3D), an installer with encryption, Linux programs on ARM|
|0.11 Audio|The built-in sound of one laptop, clean with periods of 5 ms and more. Sound for Linux programs (Firefox)|The Music app, sound for Windows programs|**The requirement of 64 samples is not met:** 1.33 ms fails. USB audio, MIDI, exclusive access, sound without an IOMMU|
|Linux programs (was "later")|Text programs, Chromium from a test image, a calculator and a text editor from Flathub|Chromium's own lock on its processes|Speed, sound on a real computer, graphics cards, ARM|
|Windows programs (was "later")|Small text programs through Wine|Ordinary installers, windows, 32-bit programs, each program with a `C:` of its own|Everything with windows and sound on a real computer, graphics cards|
|Graphics cards, Proton (was "later")||In progress: Proton draws Direct3D 11 with the processor|No graphics card is used by Toren yet|

### Came in outside the plan

None of this was in the roadmap of 0.4:

* **An app library** that installs Linux programs from Flathub ([ADR-0065](adr/0065-an-app-library-with-flathub.md)).
* **Reading FAT, exFAT, ext4 and NTFS disks**, and writing to FAT and exFAT ([FOREIGN_FS.md](FOREIGN_FS.md)).
* **Chromium's sandbox on Toren** ([ADR-0063](adr/0063-confining-chromiums-processes.md)), and the first part of the protection against
  fingerprints ([ADR-0068](adr/0068-protection-against-browser-fingerprints.md)).
* **Touchpads on I2C**, with an interpreter for ACPI's AML in user mode ([ADR-0035](adr/0035-acpi-aml-in-user-space.md)).
  Since 2027-01-01 a precision touchpad says where each finger is, and `i2c-hid-driver` makes tap to click, right click and
  two-finger scrolling of it. Not tried on a real pad yet ([#733](https://github.com/PsychoTed/Toren-OS/issues/733)). Left: smooth and sideways
  scrolling (the kernel takes whole steps of a wheel), a setting for speed and taps, and ignoring the pad while somebody types.
* **A hardware test image** for outside testers ([HWTEST.md](HWTEST.md)), and logs of crashes, the system and the hardware
  ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
* **Import and export of themes** ([THEMES.md](THEMES.md)), time zones, the clock from the network, and a weather app.
* **Changing the system's pictures with a way back** ([ADR-0064](adr/0064-changing-system-files.md)).
* **Installation on a USB disk** that leaves the computer's own disks alone ([INSTALLER.md](INSTALLER.md)).

IOMMU protection was planned, without a version. It is built ([ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)).

### Left before daily use

Not a decided order, only what is missing for somebody who wants to use Toren every day:

1. **Trust in the disk:** the release gate of 0.6, and snapshots of the user's files. The TFS library has them, but Toren has no command or schedule for them.
2. **Updates without a stick:** the owner's key, the first update from slot to slot on a real computer, then over the network.
3. **A lock screen.** Today an unlocked computer is open until it is turned off.
4. **Memory:** compressed memory and encrypted swap are built ([MEMORY.md](MEMORY.md), "Stowed pages"), and not tried on a real computer. Left of [ADR-0039](adr/0039-shared-memory-model-and-swap.md): telling the user when memory is short.
5. **Copy and paste** between Toren's own apps and Linux programs. Today it works only between the programs of one `linux` command.
6. **A browser that can be recommended:** see the next section.
7. **Graphics cards**, for video, games and large screens.
8. **Laptops:** sleep, battery level, Bluetooth and webcams do not exist.

### Does not agree with the plan

* **The browser and the kernel.** Web pages (with more than two cores) and virtual machines have a core for themselves ([ADR-0075](adr/0075-the-threads-of-a-core.md)), and the kernel is protected against Spectre v2 from Linux and Windows
  programs ([ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md)). Both were required before a browser runs foreign code. Left is a core for web pages on
  computers with at most two, which needs a page that asks other programs fewer questions. Chromium and Firefox run already, with their sandboxes, and the app library lets the user install browsers.
* **The kernel's size.** 864 KiB (2027-01-01), over the soft limit of 512. The hard limit was raised from 850 to 950 KiB (decided by John 2027-01-01,
  `tests/budget.txt`), so there are 86 KiB left. The review of its size freed 84 KiB on 2026-12-25, and the IOMMU, lent devices, sound, compressed memory
  and swap have used them since.
* **Decisions still marked as proposals.** Many ADRs whose code is on `main` still say "Proposal" ([list](adr/README.md)).
  That was so until 2026-12-29, when John approved 25 of them together. What is left is to [review them one by one](adr/README.md#status-to-review).

## Kernel track

The order was revised in December 2026 toward a usable system first: a bootable system with a
graphical session by 2027-01-01, so apps can be built in parallel with the rest of the system.
Status reflects what is merged on `main`, not what is planned. Safety and performance take precedence over the kernel's size.

|Version|Content|Status|
|-|-|-|
|0.1|Boot (BIOS + UEFI via Limine), text console, keyboard, shell, fault screen|✅|
|0.1.1|Multilingual interface (en, sv), language and keyboard as separate settings|✅|
|0.2|Buddy allocator, own page tables, W^X, KASLR, guard pages, heap, JIT memory, APIC interrupts and timer. See [MEMORY.md](MEMORY.md)|✅|
|0.3|**Automated QEMU tests** (BIOS + UEFI, `selftest` with outcome via `isa-debug-exit`), kernel threads and simple scheduler, multiple cores (SMP), reclaim bootloader memory, slab caches, structured event codes and `--json` in the shell, resource budget in the tests (kernel size and idle RAM are measured and compared with the previous version)|✅|
|0.4|User mode (ring 3), own address spaces per process, minimal syscalls, ABI v0 ([ABI.md](ABI.md))|✅|
|0.5 "Usable"|**Target 2027-01-01.** Usable means two things: (a) TFS mounted from a real disk through a user-mode storage driver (virtio-blk in QEMU, AHCI on real hardware) and (b) a minimal desktop. Runs on the test machines (ThinkPad, AMD laptop, Asus) booted from USB. See the [0.5 "Usable" checklist](#05-usable-checklist)|built, not released|
|0.6 "Own disk"|NVMe user-mode driver. TFS encryption, key hierarchy and recovery key shown at installation. Encrypted fixed installation on the Surface Pro 2, the first dedicated Toren machine. A partition layer in a process of its own that recognizes foreign partitions and never touches them without explicit confirmation ([STORAGE_DRIVERS.md](STORAGE_DRIVERS.md), [INSTALLER.md](INSTALLER.md)). Later: Standard and Vault Lock, TPM unlock. **Release gate:** TFS measured on a real SSD and HDD before release: space efficiency, write amplification and performance (no lost or unavailable space, no needless wear); the open questions in [TFS.md](TFS.md) "Disk-backed pools (0.6)" answered or deferred with a reason|built, **the gate is left**|
|0.7 "Apps"|Stable toolkit API for apps, the first apps ([APPS.md](APPS.md)), Rhai in user mode with resource limits ([ADR-0040](adr/0040-rhai-script-runner.md), [RHAI_API.md](RHAI_API.md)); the GUI binding for Rhai follows the frozen toolkit API|in progress|
|0.8 "Secure update"|Verified boot, signed updates, A/B with installed/confirmed/minimum version, anti-rollback, signed crypto policy, recovery mode ([BOOT.md](BOOT.md), [CRYPTO.md](CRYPTO.md), [ADR-0058](adr/0058-updates-without-erasing-the-disk.md))|in progress: slots and update files|
|0.9|Networking that works from the ISO ([ADR-0032](adr/0032-network-stack-and-browser-track.md), plan in [NETWORK.md](NETWORK.md)): `net-service` in user mode (smoltcp, DHCP, DNS, sockets over IPC, network as a capability), a phone or adapter by USB cable (CDC-ECM/NCM) as the fallback, `virtio-net`. Wi-Fi and most cards come with the driver VM, the main route ([DRIVER_VM.md](DRIVER_VM.md)). TLS (rustls, hybrid PQ) in the program, not in the service|mostly built|
|0.10|aarch64 in QEMU `virt`, then Raspberry Pi 5 (V3D graphics) ([AARCH64.md](AARCH64.md))|works on a Pi 5, without V3D|
|0.11|Audio ([ADR-0018](adr/0018-realtime-and-audio.md), [SOUND.md](SOUND.md)): Toren Audio Service, USB Audio Class 2, USB MIDI, exclusive channel access, shared buffers. Requirement: missed deadlines are measured with 64 samples at 48 kHz on real hardware|in progress: the service and built-in sound|
|done, 0.6|Protection between two threads of the same core (SMT), DOS-267, [#858](https://github.com/PsychoTed/Toren-OS/issues/858): what runs foreign code never shares a core with other programs (web pages only with more than two cores), and the user can choose more or less ([ADR-0075](adr/0075-the-threads-of-a-core.md)). To change it without a restart comes next||
|done, 0.6|Protection of the kernel against Spectre v2 from Linux and Windows programs and virtual machines, DOS-303, [#1119](https://github.com/PsychoTed/Toren-OS/issues/1119) ([ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md)). Toren's own programs are covered in the level Locked||
|later|Toren's own browser, not begun ([ADR-0032](adr/0032-network-stack-and-browser-track.md)): one content process per site holding only a fetch endpoint and a surface. Stage 1 in pure Rust (Blitz + `vello_cpu`, Boa for JavaScript; needs 0.9 and the Rust `std` target, [ADR-0029](adr/0029-app-facing-rust-api.md)), stage 2 Servo (also needs mlibc and a C++ toolchain for SpiderMonkey)||
|later, begun|**Protection against browser fingerprints** ([ADR-0068](adr/0068-protection-against-browser-fingerprints.md), decided): every Toren computer gives web pages the same common values. The amount of memory is done. Left: the processor's model, the number of processors, fonts and the screen. Not covered: the IP address, cookies, and how Chromium itself draws, computes and talks to servers||
|later, begun early|Linux programs and Wine: far along ([COMPATIBILITY.md](COMPATIBILITY.md)). Graphics cards through a Linux guest and Proton: in progress ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md)). Not begun: ASIO bridge for Wine (ADR-0018), bundled emulators. The checked-arithmetic lint ([#640](https://github.com/PsychoTed/Toren-OS/issues/640)) is introduced module by module||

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

Remaining (2026-12-29):

* A recorded start directly on the ThinkPad. Its results so far are from Toren in a virtual machine on it.
* The release itself ([RELEASE.md](RELEASE.md)).

### Moved, not yet done

From the old 0.5 and 0.6, scheduled when they are needed: the per-process capability budget, and the
real-time work from ADR-0018 (scheduling classes, priority inheritance,
affinity, locked memory). ADR-0018 wanted that before audio. Sound came first, with one part of it: the kernel gives the
threads of sound priority, with a limit. The rest is needed for the 64 samples of 0.11.

### Decided, but later

John, 2027-01-01: drivers and performance come first. These stay open until then, each in its issue.

* **One well-thought-out library for the apps** instead of a copy of the toolkit and the font in each, or a solution per app
  ([#920](https://github.com/PsychoTed/Toren-OS/issues/920)).
* **Less writing in TFS:** small commits must not rewrite more than they have to. SSDs wear, and on ARM Toren may run from an SD
  card. The design and its crash tests come before the change ([#272](https://github.com/PsychoTed/Toren-OS/issues/272)).
* **Own themes:** colours, and a background that is one colour or a picture, in one controlled format, with names and a graphical
  editor. One design for both issues ([#694](https://github.com/PsychoTed/Toren-OS/issues/694),
  [#695](https://github.com/PsychoTed/Toren-OS/issues/695)).
* **Choosing the screen's real mode** with a restart and a safe way back ([#953](https://github.com/PsychoTed/Toren-OS/issues/953)).

## Parallel tracks (outside the kernel, can be done at any time)

|Track|Content|Requirement before use in the kernel track|
|-|-|-|
|**The TFS library**|Separate crate (`no\_std` + `alloc`, with `std` mode for Linux). The format according to [TFS.md](TFS.md) with authentication tags, key generations, nonces and transactions **from the first writable version**|Fuzzing, simulated power losses, millions of random operations on Linux|
|**tfs-recovery**|Standalone tool for Linux, Windows and macOS that reads a volume with the recovery key|Finished and tested before 0.6 is released. No encrypted user data without working recovery. In progress ([tfs-recovery/](../tfs-recovery/README.md)): finds the pool, unlocks it, `info`, `ls` and `cp`; CI builds binaries for Linux, Windows and macOS, and the `install-virtio`/`install-ahci` cases read the installer's encrypted disk with it (password and recovery key). A real encrypted disk was read on Linux (Surface Pro 2, 2026-12-20). Left: a run on a real disk on Windows and macOS ([#650](https://github.com/PsychoTed/Toren-OS/issues/650))|
|**Crypto format and signing tools**|Key packages, manifest format, `dsign` tool ([CRYPTO.md](CRYPTO.md))|Test vectors, audited libraries|
|**Linux personality** ([ADR-0042](adr/0042-linux-personality-library-and-process.md))|Library [`linux/`](../linux/README.md) that answers Linux system calls, tested with real programs on ordinary Linux. On Toren unmodified programs run with several processes, threads, network and windows|In use. What is missing is in [COMPATIBILITY.md](COMPATIBILITY.md)|
|**aarch64**|`make check-arm` in every test run and `make test-arm` in CI, so the architecture layer does not rot|Runs automatically|
|**Hypervisor** ([ADR-0021](adr/0021-hypervisor-prototype.md), [ADR-0044](adr/0044-virtual-machine-capability.md))|No longer a prototype: it runs the Linux guests for network and sound, on Intel and AMD, and is in the ordinary kernel since 2026-12-23. Open: AVX in guests, more than one processor, more than 192 MiB|In use|

## Investigations before a milestone

|Investigation|Before|Questions|
|-|-|-|
|**GPU strategy** ([ADR-0017](adr/0017-personalities-and-abi-preparations.md))|0.10 (Pi 5) and Linux compatibility. 0.5 uses the firmware framebuffer with CPU rendering|Own drivers, ported drivers (LinuxKPI-like), Magma, Linux-based driver domain, virtio-gpu as first platform. Fixed already: the system owns the primary display ([ADR-0022](adr/0022-driver-strategy.md)). **Decided** in [ADR-0071](adr/0071-graphics-sound-and-other-devices.md): the card is lent to a small Linux guest, and programs reach it through `virtio-gpu` with Venus. Being built. Open: computers with only one graphics unit, V3D on the Pi 5|
|**Driver VM** ([ADR-0022](adr/0022-driver-strategy.md), [DRIVER_VM.md](DRIVER_VM.md))|Done|In the ordinary image, for network cards on USB and PCI, tried on real computers|
|**Audio** ([ADR-0018](adr/0018-realtime-and-audio.md))|0.11|Ableton Live and plugins in current Wine, the ASIO interface and its license, reusable UAC2 and MIDI drivers, clock domains with multiple sound cards|

## Open questions

* Before 1.0: is the hardware log still on from the start? It is while Toren is in development
  ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
* How much of the toolkit API in 0.7 must be frozen before the first outside apps are written?
  Decided in [ADR-0033](adr/0033-app-toolkit-api.md): SemVer `0.7.x` keeps the listed surface
  unbroken; 1.0 only after three real apps, one built only from the public docs (or by an outside
  contributor), with every doc gap it hit fixed first.

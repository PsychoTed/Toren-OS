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
ABI work. Review size after the first successful USB boot on real hardware.
Safety and performance take precedence over size.

|Version|Content|Status|
|-|-|-|
|0.1|Boot (BIOS + UEFI via Limine), text console, keyboard, shell, fault screen|✅|
|0.1.1|Multilingual interface (en, sv), language and keyboard as separate settings|✅|
|0.2|Buddy allocator, own page tables, W^X, KASLR, guard pages, heap, JIT memory, APIC interrupts and timer. See [MEMORY.md](MEMORY.md)|✅|
|0.3|**Automated QEMU tests** (BIOS + UEFI, `selftest` with outcome via `isa-debug-exit`), kernel threads and simple scheduler, multiple cores (SMP), reclaim bootloader memory, slab caches, structured event codes and `--json` in the shell, resource budget in the tests (kernel size and idle RAM are measured and compared with the previous version)|✅|
|0.4|User mode (ring 3), own address spaces per process, minimal syscalls, ABI v0 ([ABI.md](ABI.md))|✅|
|0.5|Capability system, IPC and process isolation ([CAPABILITIES.md](CAPABILITIES.md), [IPC.md](IPC.md)). The shell and translations move out of the kernel. `cap list`. **Requirement: per-process capability budget** (CAPABILITIES.md). **Real-time (ADR-0018):** scheduling classes (time-sharing + real-time with fixed priority as capability, with ceiling limit), priority inheritance in wait primitives and IPC, latency measurements with worst case and jitter|next|
|0.6|User-mode drivers ([ADR-0026](adr/0026-user-space-driver-abi.md)), starting with xHCI and HID boot keyboard and mouse. Shared memory as capability, IOMMU (QEMU `intel-iommu`). USB input bring-up can use Basic mode. Rhai in user mode with resource limits. **Real-time (ADR-0018):** high-resolution one-shot timers (ClockEvent), thread and interrupt affinity, locked memory without page faults||
|0.7|After USB input, bring up virtio-blk in user mode, then read-only AHCI, then read-only NVMe on the same driver ABI. AHCI is required for the Surface, the first dedicated Toren machine. Basic persistent storage reads TFS images created on Linux.||
|0.8|Integration of the separately developed and tested TFS: read/write, snapshots, encryption, key hierarchy, recovery key at installation||
|0.9|Verified boot, signed updates, A/B with installed/confirmed/minimum version, anti-rollback, signed crypto policy, recovery mode ([BOOT.md](BOOT.md), [CRYPTO.md](CRYPTO.md))||
|0.10|Basic networking (virtio-net, TCP/IP in user mode, TLS with hybrid PQ)||
|0.11|aarch64 in QEMU `virt`, then Raspberry Pi 5||
|0.12|Basic graphical interface (virtio-gpu, then V3D on Pi 5). Design direction: [GUI.md](GUI.md)||
|0.14|Audio (ADR-0018): Toren Audio Service, USB Audio Class 2, USB MIDI, exclusive channel access, shared buffers. Requirement: missed deadlines are measured with 64 samples at 48 kHz on real hardware||
|later|Linux compatibility (start with a statically linked program), advanced graphics, emulators, Wine, ASIO bridge for Wine (ADR-0018)||

## Parallel tracks (outside the kernel, can be done at any time)

|Track|Content|Requirement before use in the kernel track|
|-|-|-|
|**The TFS library**|Separate crate (`no\_std` + `alloc`, with `std` mode for Linux). The format according to [TFS.md](TFS.md) with authentication tags, key generations, nonces and transactions **from the first writable version**|Fuzzing, simulated power losses, millions of random operations on Linux|
|**tfs-recovery**|Standalone tool for Linux, Windows and macOS that reads a volume with the recovery key|Finished and tested before 0.8 is released. No encrypted user data without working recovery|
|**Crypto format and signing tools**|Key packages, manifest format, `dsign` tool ([CRYPTO.md](CRYPTO.md))|Test vectors, audited libraries|
|**aarch64 skeleton**|`make check-arm` in every test run so the architecture layer does not rot|Runs automatically|
|**Hypervisor prototype** ([ADR-0021](adr/0021-hypervisor-prototype.md))|Optional `hypervisor` feature (off by default) with x86_vcpu: minimal guest, host timer and FPU isolation, no leaks. Proven on Intel hardware; AMD and full XSAVE open|Runs on real hardware (CI cannot run nested VMX), code reviewed, `THIRD_PARTY_NOTICES.md` complete before merge|

## Investigations before a milestone

|Investigation|Before|Questions|
|-|-|-|
|**GPU strategy** ([ADR-0017](adr/0017-personalities-and-abi-preparations.md))|0.12|Own drivers, ported drivers (LinuxKPI-like), Magma, Linux-based driver domain, virtio-gpu as first platform. Fixed already: the system owns the primary display ([ADR-0022](adr/0022-driver-strategy.md))|
|**Driver VM** ([ADR-0022](adr/0022-driver-strategy.md))|after 0.6 (IOMMU) and 0.10|VMM for a Linux guest, service protocol, first passthrough device (a separate PCIe NIC) on hardware with VT-d/AMD-Vi. Not a release requirement until proven on real hardware|
|**Audio** ([ADR-0018](adr/0018-realtime-and-audio.md))|0.14|Ableton Live and plugins in current Wine, the ASIO interface and its license, reusable UAC2 and MIDI drivers, clock domains with multiple sound cards|

## Open questions

* Should 0.7 have a simple temporary format, or read TFS images directly? The proposal above is the
latter, to avoid writing a filesystem that will be thrown away.
* When is SMP needed? It is listed in 0.3 but can be moved if it delays the test infrastructure.


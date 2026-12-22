# ADR-0022: Driver strategy: Linux drivers in an isolated VM first, a compatibility runtime later, no general own-driver programme

- **Status:** Decided (direction; each generation gets its own design ADR before implementation)
- **Type:** Architecture
- **Date:** 2026-12-10

## Context

Hardware support decides whether anyone can use the system. Linux has drivers for almost everything;
writing our own for ordinary hardware would take more people and years than the project will ever
have, and every driver would be new, unreviewed code close to hardware. At the same time the system's
promises (microkernel, capabilities, the user owns their data, trusted UI) must not depend on code we
cannot review.

The project already says that drivers run in user mode with IOMMU-limited DMA
([ADR-0003](0003-microkernel.md), [ARCHITECTURE.md](../ARCHITECTURE.md),
[HARDWARE_PORTABILITY.md](../HARDWARE_PORTABILITY.md), invariant I7 in
[SECURITY_MODEL.md](../SECURITY_MODEL.md)). It does not say where the drivers come from. This ADR
answers that, as decided by the project owner on 2026-12-10. A research note (driver compatibility and
hardware enablement, 2026-12-10) was used as input; claims taken from it were checked against the
sources listed at the end.

Two existing systems show the two halves of the idea:

- **FreeBSD LinuxKPI** implements Linux kernel interfaces on top of the FreeBSD kernel and is used to
  port Linux DRM graphics drivers (amdgpu, i915) with few changes to the upstream code (`drm-kmod`). It
  shows how to *port* Linux drivers and keep up with upstream. The drivers run in the FreeBSD kernel,
  so it shows nothing about isolation.
- **Genode DDE-Linux** (`lx_emul`, `lx_kit`) runs Linux-derived drivers as isolated user-mode
  components, with tooling that finds the Linux symbols a driver needs and generates stubs. It shows how
  to *isolate* them.

## Decision

### 1. No general own-driver programme

Writing native drivers for ordinary hardware is **not a project goal**. Native code stays where the
kernel itself needs it (boot, interrupt routing, IOMMU, virtualization, resource ownership). A native
driver is a **justified exception**, decided case by case, for example:

- virtio devices (`virtio-blk` in 0.7, `virtio-net` in 0.10, `virtio-gpu` in 0.12), which are small,
  documented and needed before any VM or compatibility layer exists;
- the USB CDC-ECM/NCM class (phones and standard USB Ethernet adapters), as the fallback way online
  (amended 2026-12-22, [ADR-0032](0032-network-stack-and-browser-track.md) section 6);
- one or two families of wired network cards, for machines where the VM cannot take the card (no IOMMU, or no
  virtualization; owner decision 2026-12-22, [NETWORK.md](../NETWORK.md));
- fixed hardware on the Raspberry Pi 5, where a VM is not available (see open questions);
- the boot framebuffer (section 4).

### 2. Generation 1: Linux drivers in an isolated Linux VM

- A minimal, version-pinned Linux guest runs on our hypervisor ([ADR-0021](0021-hypervisor-prototype.md))
  and owns only the devices explicitly assigned to it. It offers them to the rest of the system as
  services over narrow, versioned protocols (shared buffers and queues; existing virtio protocols are
  evaluated before inventing new ones).
- **The Linux guest kernel is untrusted and is not audited.** Auditing a whole Linux kernel is not
  possible for this project, so we do not pretend to. Instead the design assumes the guest may be
  compromised or buggy at any time. A compromised guest may lose or corrupt what passes through the
  device it owns (for example network traffic, which must therefore be protected end to end, e.g. TLS),
  but it **must not** reach host memory, DFS, other devices or other guests.
- The review requirement therefore applies to the **trusted side**: our kernel, the hypervisor, the
  VMM, device-assignment and IOMMU code, and the host-side service endpoints that parse what the guest
  sends. Everything coming from the guest is validated as untrusted input (sizes, handles, state
  transitions, buffer lifetimes).
- Start with one guest for experiments; separate guests per device or trust domain are preferred for
  production when the cost is acceptable.

### 3. Generation 2: a compatibility runtime outside ring 0

- Selected Linux drivers are compiled from source against our own compatibility runtime that
  implements the Linux kernel interfaces they need (memory, DMA, PCI/MMIO, interrupts, timers,
  workqueues, locks, RCU, firmware loading, subsystem interfaces such as DRM) on top of our capabilities.
  Each driver runs in its own **user-mode** process with its own IOMMU domain.
- It is a hybrid: **FreeBSD LinuxKPI's porting approach** (track upstream, keep driver patches minimal,
  fix the compatibility layer instead of the driver) with **Genode DDE's isolation** (one driver per
  protection domain, driver-specific dependency closures instead of emulating all of Linux).
- Source compatibility, not binary `.ko` loading: Linux promises no stable in-kernel ABI.
- Unsupported calls fail explicitly. A stub must never return success for something security- or
  hardware-critical.
- A ported driver is code that runs in our system and is reviewed like other adopted code (dependency
  closure, `unsafe`, DMA and error paths), even though it runs isolated.

### 4. Both generations behind the same device-service contracts

- Applications and system services talk to **device-service contracts** (network, block, display,
  audio, USB, …) that we define and version. Whether a contract is served by the Linux VM, a ported
  driver or a native driver is a backend choice, made by policy and invisible to clients.
- Both generations may coexist indefinitely: a common device can move to Generation 2 while rare
  devices stay in the VM. Generation 1 is not a temporary hack that disappears, and it must not become
  something the kernel depends on.
- Device-service contracts are kept separate from the privileged hardware-resource interfaces (PCI
  ownership, DMA mapping, interrupts, MMIO), and no generic "ioctl for everything" is introduced.

### 5. The display stays with the system

- **The system keeps the screen:** the firmware framebuffer (Limine/GOP) with CPU rendering, as today.
  The compositor that owns the screen and the trusted UI of [ADR-0019](0019-gui-in-user-mode.md) and
  [ADR-0020](0020-surface-contract-lifecycle-and-recovery.md) stay trusted because no untrusted guest
  can draw on, read or hide the screen.
- The same GPU cannot be owned by both the system and a guest. **GPU passthrough to a guest comes
  later**, or with a second GPU, and requires revisiting the trusted-dialog guarantees before it is
  allowed. The GPU strategy investigation before 0.12 ([ROADMAP.md](../ROADMAP.md)) remains open; this
  ADR only fixes that the system owns the primary display.

### 6. Device passthrough rules

1. **The first device passed through is a separate PCIe network card.** Not storage: raw disk access
   would put the Linux guest inside DFS's trust model. Not the GPU (section 5).
2. **IOMMU (Intel VT-d or AMD-Vi) is mandatory** for passthrough, with interrupt remapping where the
   hardware has it. If isolation cannot be established (no IOMMU, a shared IOMMU group, no usable
   reset), assignment is refused: **fail closed**, never a fallback without IOMMU. This rule is about
   devices that do DMA themselves. Forwarding the transfers of one USB device, while the host keeps the
   USB controller, gives the guest no DMA and needs no IOMMU ([DRIVER_VM.md](../DRIVER_VM.md), amended
   2026-12-22).
3. **Reset and revocation are required.** Before a device or its memory is reused after a guest
   crashes or is stopped, its DMA is revoked and the device is reset or quarantined, as
   [HARDWARE_PORTABILITY.md](../HARDWARE_PORTABILITY.md) already requires for user-mode drivers.
4. **Physical passthrough is not a release requirement** until it has been shown on real hardware. That
   needs a machine with a usable IOMMU and a separately resettable NIC in its own IOMMU group. The
   current test machine cannot do it: Intel lists the i5-3230M as VT-x with EPT but without VT-d,
   and the laptop's firmware has no VT-d option.

### 7. Licences

The existing policy ([ADR-0017](0017-personalities-and-abi-preparations.md),
[COMPATIBILITY.md](../COMPATIBILITY.md)) applies:

- **Linux** (GPL-2.0): no Linux code in our codebase. Running Linux as a separate guest, unmodified or
  with its own patches kept in its own tree, is fine. For Generation 2 this means the compatibility
  runtime is our own code; which driver sources may be built against it, and how they are distributed,
  is decided in the Generation 2 ADR.
- **FreeBSD LinuxKPI**: BSD-licensed files may be reused after checking each file and version.
- **Genode** (AGPLv3 with a linking exception): inspiration only, no code.
- Firmware blobs have their own terms and cannot be source-audited; they need an explicit firmware
  policy before a device that requires them is supported.

### 8. Relation to ADR-0017

Linux **application** compatibility ([ADR-0017](0017-personalities-and-abi-preparations.md): Linux
personality, in-process translation of the user-space ABI) and Linux **driver** compatibility (this
ADR: in-kernel Linux interfaces and hardware access) are separate problems. They may share native
primitives (shared memory, waiting, the hypervisor) but are designed and decided separately. A Linux
VM for drivers does not change ADR-0017's decision that a VM is only the fallback for applications.

## Alternatives considered

- **Write our own drivers.** The approach of most hobby and research OSes. Gives full control and
  auditable code, but limits the system to a handful of devices for years. Rejected as a programme; kept
  as an exception (section 1).
- **Only Generation 2, no VM.** Fewer moving parts at runtime, but every driver needs porting work
  before anything works, and the compatibility runtime would have to exist before the first useful
  device. The VM gives a usable system much earlier.
- **Linux drivers inside our kernel (LinuxKPI as in FreeBSD).** Breaks the microkernel principle and
  puts GPL code in ring 0. Rejected.
- **Binary Linux module (`.ko`) loading.** No stable in-kernel ABI to target. Rejected.
- **Windows driver compatibility.** Proprietary binaries, another large kernel interface, nothing to
  audit. Out of scope.
- **Hand the GPU to the Linux VM from the start.** Gives acceleration early but makes an untrusted
  guest the owner of the screen, which breaks the trusted UI. Postponed (section 5).

## Consequences and accepted drawbacks

- Generation 1 needs a lot that does not exist yet: a VMM that can boot Linux (multiple vCPUs,
  interrupt injection, virtio back ends), IOMMU support (0.6), capabilities and IPC (0.5) and a
  networking stack (0.10). ADR-0021 is only the first step.
- A Linux guest costs memory, boot time and power, and adds latency on every device operation through
  the service protocol. Accepted for functionality first; the VM is also the reference for measuring
  later ports. No performance targets are set yet.
- Without a working IOMMU on a machine, devices that would need the VM are simply unavailable there.
  That is intended (fail closed).
- The Raspberry Pi 5 has limited IOMMU support ([SECURITY_MODEL.md](../SECURITY_MODEL.md)), so the
  Generation 1 model does not carry over directly; that track relies more on native exceptions.
- Untrusted Linux code still processes data that passes through its devices. The system's guarantees
  for that data come from encryption and validation on the trusted side, not from the guest.

## Open questions

- Hardware for the first passthrough test (desktop with VT-d or AMD-Vi and a separate PCIe NIC).
- Where the VMM runs and how guests are created via capabilities (follow-up to ADR-0021).
- Service protocol per device class, and how much of virtio is reused.
- Linux baseline, guest configuration, update and signing of the guest image.
- One guest or several (isolation granularity), and memory accounting for guests.
- Firmware policy.
- aarch64: whether and how a driver VM is possible on the Pi 5.

## Sources (fetched 2026-12-10)

- FreeBSD LinuxKPI: <https://github.com/freebsd/freebsd-src/tree/main/sys/compat/linuxkpi>;
  drm-kmod: <https://github.com/freebsd/drm-kmod>.
- Genode: <https://genode.org/>; licence change to AGPLv3 with a linking exception:
  <https://genode.org/news/open-source-license-update> (2017).
- Intel Core i5-3230M specification (VT-x with EPT: yes; VT-d: no):
  <https://www.intel.com/content/www/us/en/products/sku/72164/intel-core-i53230m-processor-3m-cache-up-to-3-20-ghz-rpga/specifications.html>.

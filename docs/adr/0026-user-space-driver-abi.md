# ADR-0026: User-space driver ABI

* **Status:** Decided
* **Type:** Architecture
* **Supplements:** [ADR-0022](0022-driver-strategy.md), [ADR-0023](0023-capabilities-and-ipc-implementation.md), [ADR-0025](0025-secure-attention-key-and-display-path.md)
* **Date:** 2026-12-13

## Context

USB input comes before NVMe. The first userspace driver is an xHCI driver
with HID boot keyboard and mouse support. USB input, virtio-blk and NVMe
need the same PCI, MMIO, DMA and interrupt primitives. The supervisor owns
device assignment. The kernel enforces the assignments, owns resource
configuration and handles teardown when a driver cannot cooperate.

## Decision

### PCI device capability

The kernel enumerates PCIe through ECAM using the ACPI MCFG ranges or,
on ARM platforms that use it, host bridge ranges from the device tree. It
validates each segment and bus range before accessing configuration space
and records the resources assigned to each function. The supervisor grants
one device capability to the process assigned that function. The kernel
checks every operation against that grant and the function's lifetime.
Functions that cannot be isolated independently are treated as one
isolation group when determining whether the assignment can be made.

Configuration reads are scoped to the granted function. Writes are
filtered by register and field. BAR programming, bridge windows,
interrupt routing, and PCI Command bits controlling decoding or bus
mastering are kernel-owned. Device enablement and DMA arming are explicit
kernel operations. A driver cannot change these settings through an alias
or through a write spanning multiple fields.

### MMIO capability

A device grant can authorize MMIO mappings within its assigned memory
BARs. The kernel checks the full, page-rounded interval against the BAR
and rejects requests covering another device, RAM, or kernel memory.
The whole BAR must also stay clear of firmware-reserved memory map
ranges (DOS-160): any overlap with a reserved entry under 256 KiB is
denied, and a larger entry is read as an address window, accepted only
when it holds the whole BAR (the rule Linux 6.2 uses for
EfiMemoryMappedIO). Each such BAR is named in the boot log.
Mappings are uncached for control registers, with write combining for
regions that explicitly support it. They are non-executable and preserve
[physical W^X](0015-physical-wx.md). Revocation removes the mapping before
the device or its ranges can be reassigned.

### Driver fast path

Submitting and completing I/O must have a userspace fast path with no
mandatory per-operation kernel transition. Drivers use DMA-backed queues
and directly mapped doorbells, with interrupts available as a blocking
wake-up option. Drivers can drain multiple completions after one wake.
Kernel-filtered register access is for initialization, configuration and
error handling. The Basic shared-page limitation below is an explicit
exception for devices whose layout prevents a direct mapping.

### MSI-X mappings by tier

The kernel validates the entire MSI-X table and Pending Bit Array (PBA)
ranges against their BARs, including every page they overlap.

* **Full, with interrupt remapping active:** the kernel may grant direct
  mappings of table and PBA pages when it has verified interrupt source
  isolation for the assigned device. It programs the remapping entries
  and prevents unremapped delivery. Table writes cannot select a vector or
  destination outside the device's authorised remapping entries. This
  follows the direct-mapping model represented by Linux VFIO's
  `VFIO_REGION_INFO_CAP_MSIX_MAPPABLE`.
* **Basic, without interrupt remapping:** the kernel excludes all table
  and PBA pages from direct mappings and rejects aliases. It programs
  the MSI-X table on the driver's behalf. On a shared page, the kernel
  filters access to approved non-MSI-X registers. If filtered access is
  unavailable, the mapping request fails.

If an MSI-X table or PBA page in Basic also contains a fast-path register,
log the overlap at driver startup and record the filtered path as a known
performance limit. Measure its cost when the NVMe driver lands and record
the result in [metrics.tsv](../../tests/metrics.tsv). Make performance
claims from those measurements.

### DMA buffer capability

The kernel allocates zeroed, pinned pages against the driver's quota and
knows their physical addresses. Allocation accounts for device
addressability, alignment, length and access direction. The driver receives
a device-visible DMA address or segments through the same ABI on all
platforms. The address is valid for this device and this mapping lifetime.
With VT-d or AMD-Vi, the kernel supplies an I/O virtual address in that
device's domain. In a Basic configuration without translation, the address
can correspond to physical memory. Drivers consume the returned address
rather than calculating it from a userspace pointer. Adding domains later
therefore requires no driver ABI change.

Free and revoke follow [the DMA buffer lifecycle](../MEMORY.md#dma-buffers-ownership-and-lifecycle-ahead-of-user-mode-drivers).
The kernel blocks new submissions and quiesces the affected DMA before
reuse. With an IOMMU it removes mappings and waits for IOTLB invalidation,
including device translation caches where applicable. Lazy invalidation
is prohibited on this path. Pages remain pinned and charged if completion
cannot be established.

### IRQ capability

The kernel configures MSI or MSI-X where available, with legacy INTx as
a fallback. Direct access to the MSI-X table follows the tier policy
above. Interrupt remapping entries remain kernel-owned. The IRQ capability binds a device interrupt to an existing
notification object. The driver uses a single `notify_wait` call to wait
for interrupt and other notification bits. It drains device completion
state on wake because notifications can coalesce. The kernel controls
masking, interrupt routing and the INTx acknowledgement/rearm contract,
including shared lines. Revocation stops delivery to the retired driver.

### Driver exit and revocation

The kernel closes access to interrupt delivery and MMIO before retiring an
assignment. It disables PCI bus mastering and quiesces outstanding
transactions. It resets or otherwise isolates the function as required
by the device. Clearing bus mastering alone does not establish that
already issued transactions completed. The kernel frees DMA pages only
after safe quiescence and, where applicable, IOMMU unmap and completed
invalidation. If the device cannot be quiesced, the kernel quarantines it
and its pages until a safe reset. A replacement gets a fresh grant after
the previous assignment has been torn down.

### Other drivers on the same ABI

**Virtio-blk.** A modern PCI transport reads its feature and queue
configuration from scoped BAR mappings. The driver allocates DMA for
virtqueues and request data, programs the device with the returned DMA
addresses, and handles completions through IRQ notifications. Feature
negotiation and block requests belong to the userspace driver.

**NVMe.** Submission and completion queues, data buffers and PRP lists
use DMA memory. The driver accesses doorbells directly in BAR0 starting
at offset `0x1000`, with byte stride `4 << CAP.DSTRD`. The kernel validates
the mapped range and applies the Basic shared-page rule where needed.
The driver uses MSI-X completion notifications where available. Hardware
bring-up starts with Identify and read operations on an explicitly
selected namespace. Writes and TFS-backed persistent storage are later
work.

**Network.** A native wired NIC driver, if one is written, uses the same capabilities as NVMe: rings and
buffers in DMA memory, MSI or MSI-X, doorbells in a BAR. It needs a retire profile in the kernel
([ADR-0034](0034-driver-manifests.md) section 3) before it may do DMA. Frames go to `net-service`
over shared memory; the driver does not parse them ([NETWORK.md](../NETWORK.md)). USB network devices
need nothing new here: `xhci-driver` serves them with its existing grant.

### Security tiers (owner decision, 2026-12-13)

**Full.** Requires active, verified IOMMU DMA isolation (VT-d or AMD-Vi)
and interrupt remapping, TPM 2.0, and enabled Secure Boot. Interrupt
remapping validates that device-generated interrupts are authorized for
the requesting device. DMA translation alone leaves interrupt delivery
outside that protection. All isolation guarantees apply within
the [security model](../SECURITY_MODEL.md). Enable DMA remapping as early
as possible, with DMA denied until a domain is configured. Honour firmware
pre-boot DMA protection declarations when present in the DMAR/IVRS
description, preserve protection through the handoff, and verify Toren's
own enforcement. A table or firmware declaration alone is insufficient
evidence of active protection.

**Basic.** Installation and normal operation remain available. Treat
DMA-capable drivers and their devices as part of the trusted computing
base in this tier. A machine without VT-d or
AMD-Vi, such as the i5-3230M ThinkPad test system, cannot enforce the DMA part of
I7. Start only needed DMA drivers, disable bus mastering and hotplug on
unused ports at boot, and use AMD SME where available. SME addresses a
different risk and supplies no per-device DMA confinement. On an
IOMMU-capable machine such as the i5-7200U Asus test system, the reported tier
depends on active enforcement and the other Full requirements.

Boot and the `security` command show the active tier and its reason, such
as `Basic: no IOMMU`. The report distinguishes available hardware from
active protections. The hardware limitation is reported plainly and never
blocks installation. The tier names describe the intended policy. Current
IOMMU table discovery does not qualify as Full. I7 driver isolation is
a design requirement and is not implemented yet.

## Alternatives considered

* Expose unrestricted PCI access to each driver. This would let drivers
  change resource assignments or DMA policy beyond the granted device.
* Specify USB-only calls first. The same allocation, mapping, notification
  and teardown requirements already apply to block devices.

## Consequences and accepted drawbacks

Kernel implementation proceeds in small PRs, in order: PCI
enumeration, PCI device capabilities, MMIO, DMA, then IRQ capabilities.
Each stage has self-tests, including out-of-BAR mappings, forbidden BAR
writes, Basic mappings overlapping MSI-X table or PBA pages, DMA access
after revoke, IRQ use after driver exit, and quota exhaustion. Teardown
tests assert
that pages cannot be reused until the device is quiesced and required
invalidations have completed.

After the kernel primitives, an isolated xHCI/HID process uses only the
granted device resources and the supervisor-supplied input connection.
The first target is root-hub enumeration and HID boot keyboard and mouse,
including ordinary wired devices and compatible dongles. Hubs are limited
to what that target requires. Hotplug polish and other device classes are
deferred. Review permissive references such as Redox `xhcid` and
`usbhidd` or suitable Rust crates before use. Verify licenses per
component and file and record vendored versions and hashes in
[THIRD_PARTY_NOTICES.md](../../THIRD_PARTY_NOTICES.md).

USB feeds the same raw input path as PS/2, including SAK detection.
Driver exit is input loss and requests compositor recovery under GUI-025.
QEMU acceptance uses `-device qemu-xhci -device usb-kbd -device usb-mouse`
for typing, mouse movement and Ctrl+Alt+Del. A driver-exit test exercises
input recovery and verifies the DMA reclamation order. Later hardware
tests target the ThinkPad, AMD laptop and Asus mini PC with a USB dongle.
Virtio-blk, read-only NVMe and on-disk TFS follow USB input.

Exact syscall numbers, rights bits and wire formats are deferred to
reviewed implementation PRs and their matching updates to [ABI.md](../ABI.md).

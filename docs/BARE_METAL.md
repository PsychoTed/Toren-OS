# Bare-metal bring-up

## Boot and storage

Boot the Limine ISO from a USB stick using firmware. Use a RAM-backed TFS
volume to exercise the system without mounting or modifying the installed
OS. Firmware loads the boot image. Toren does not need a USB mass-storage
driver for this test.

Bring up the userspace disk driver in the following order. Steps 1 and 2 are done (ADR-0026 device
assignment, `virtio-blk-driver`), and AHCI came before NVMe: `ahci-driver` serves SATA disks on real
hardware, writing only to a disk with a Toren TFS partition or after installer confirmation
([STORAGE\_DRIVERS.md](STORAGE_DRIVERS.md), [INSTALLER.md](INSTALLER.md)). The NVMe driver came later; it finds
real disks, but writing has only been tried in QEMU.

1. Define the device assignment contract before handing a device to a
   process. It must scope PCI configuration and MMIO to that device, limit
   DMA to assigned buffers, and deliver only the device's interrupts.
   Revoke access and stop DMA before recycling buffers or changing owners.
2. Run virtio-blk against a disposable QEMU image. Start with capacity
   detection and bounded block reads. Check failure, reset, and teardown
   before adding write operations.
3. On real hardware, use an NVMe build that refuses writes. Identify the
   controller and namespace and verify known blocks. Enable writes only
   on a disk explicitly selected and confirmed by the operator as
   sacrificial. A normal boot must never enable writes to internal disks
   automatically.

Review and record the precise revision and license for each adopted
driver component in [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
Track the device ABI separately from the driver implementation.

## PCI discovery

On x86, Toren copies validated MCFG allocations before reclaiming ACPI
memory. Read-only ECAM enumeration starts at the first bus in each
allocation and follows configured PCI-to-PCI bridges. Root buses that
require ACPI namespace discovery and ARM device-tree enumeration remain
future work. The `acpi` command lists the discovered functions by PCI
address, vendor, product and class; `hwinfo` shows the storage, network, USB, sound and
display controllers with their driver state. Alternative Routing-ID Interpretation
(ARI) and functions beyond the conventional eight per device are not
supported yet. Device assignment grants mediated configuration reads and
the device's MMIO BARs (sub-page BARs only under the rules of DOS-176), DMA
buffers and MSI/MSI-X under [ADR-0026](adr/0026-user-space-driver-abi.md).

## Compositor recovery

The session launcher reserves display and input for one compositor restart.
On exit status 2 it revokes old grants and resets input while retaining the
reservation. Input arriving during the gap is discarded. It starts the same module with fresh grants and transfers a
new GUI endpoint to each reconnecting client on its private `gui-reconnect`
channel. The five-second reconnect window begins when the supervisor observes
the original compositor exit. A second failure or a failed launch returns display and input to
the console. Ordinary process exit returns them directly.

The QEMU test checks that two clients reconnect and repaint after restart,
including after more than five idle seconds. It checks the trusted view
on the replacement before forcing another input failure and verifies
that another process can claim the display. The kernel self-test also
checks discarded gap input and a rejected replacement launch.

Move this temporary kernel supervisor to user mode alongside the independent
input guard. The guard signals the supervisor, which owns the session
reservation and coordinates recovery.


Secure attention input follows [ADR-0025](adr/0025-secure-attention-key-and-display-path.md)
with the initial detector inside the compositor. Measure physical mouse queue occupancy
and loss separately from synthetic event bursts.

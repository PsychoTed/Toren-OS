# Bare-metal bring-up

## Boot and storage

Boot the Limine ISO from a USB stick using firmware. Use a RAM-backed TFS
volume to exercise the system without mounting or modifying the installed
OS. Firmware loads the boot image. Toren does not need a USB mass-storage
driver for this test.

Bring up the userspace disk driver in the following order.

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

## Compositor recovery

The current session starts one compositor and one endpoint per client.
Process exit revokes the display and input grants and returns the screen
to the console. A conforming supervisor needs to retain an exclusive
session reservation across instance restarts, detach the old mappings and
input binding, and grant fresh capabilities only to the same compositor
image it launched. Exit status 2 requests restart. Ordinary exit,
runtime error and unrelated processes do not acquire that privilege.

Before enabling automatic restart, verify that existing clients receive
peer loss, can reconnect, and cannot submit work against a retired
session. Exercise failed restart as well as successful restart so the
screen returns to the console if recovery fails. The policy belongs with
the session launcher and follows [ADR-0020](adr/0020-surface-contract-lifecycle-and-recovery.md).

Secure attention input follows [ADR-0025](adr/0025-secure-attention-key-and-display-path.md)
with the initial detector inside the compositor. Measure physical mouse queue occupancy
and loss separately from synthetic event bursts.

### User-space virtio-blk driver

- New user program `virtio-blk-driver`: modern virtio-blk over PCI on the driver ABI (MMIO, DMA and bus-master capabilities), with capacity, read, write and flush; completion is polled for now.
- The kernel admits modern virtio-blk functions as a second driver class next to xHCI and resets the device before the grant and on retirement.
- New QEMU test case `virtio-blk-driver` with a scratch disk image; the host checks that the writes reached the image.
- Design of the block service `tfs-server` will use instead of `MemDevice` in docs/STORAGE_DRIVERS.md.

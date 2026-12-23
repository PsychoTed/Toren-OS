### aarch64: PCIe, USB keyboard and mouse
- PCI moved from `arch/x86_64` to `arch` and serves both architectures. On aarch64 the kernel finds QEMU's PCIe host
  in the device tree and gives drivers message interrupts through GICv2m. A host with DMA that is not coherent, or
  with translated addresses, is refused with a line in the log.
- The USB, virtio, AHCI and NVMe driver processes run unchanged on aarch64. The shell and the desktop take a USB
  keyboard and mouse, also behind a hub (`make run-arm`).
- `make test-arm` runs the PCI, USB and storage driver cases. On x86-64 nothing is meant to change.

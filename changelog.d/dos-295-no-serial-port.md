### Kernel: computers without a serial port start again when they have an IOMMU (DOS-295)

- A computer without a COM1 port, as most are, stopped during start as soon as its IOMMU was on. After it moves the interrupt lines, the kernel empties the serial port, and a port that is not there always answers that there is more to read. Seen on an Asus GL753VD.
- Two QEMU cases, `no-serial-iommu-intel` and `no-serial-iommu-amd`, start without a serial port.
- `hwinfo` says "no IOMMU" for a network card when the IOMMU is off, not that the card goes past it.

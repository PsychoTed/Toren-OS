### Kernel: AMD's IOMMU protects memory and interrupts too

- On computers with AMD-Vi a device now reaches only the buffers that the kernel gave its driver and sends only its own interrupt, as with Intel VT-d. A device without a driver reaches nothing (ADR-0062, step 4).
- `security` and `hwinfo` say that it is on, or why not. `iommu=off` turns it off.
- The devices, the memory ranges and the I/O APICs in AMD's table are read, also in its newer formats.
- `TEST_IOMMU` takes `intel` or `amd`.
- Not tried on a real computer.
- The kernel grows by 8 KiB, to 700 KiB (hard limit 768). The IOMMU's tables take 44 KiB of RAM with one disk driver on AMD.

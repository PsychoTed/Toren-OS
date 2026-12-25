### Kernel: with Intel VT-d a device sends only its own interrupt

- A device sends an interrupt by writing to a special address, so one that could write there could send any interrupt to any CPU. Where the IOMMU can check interrupts, a device now sends only the one that the kernel gave its driver, and none after the driver has ended (ADR-0062, step 3). The serial port, the keyboard, the mouse and touchpads go through the same check.
- An interrupt that is stopped is written in the log and counted in `security`, and a device that goes on loses its driver.
- `security` has a line of its own for this, and `hwinfo` says why if a unit does not check interrupts. Memory is protected all the same.
- Not done yet: AMD's IOMMU. Not tried on a real computer.
- `sys_info` kind 17 says for each unit whether it checks interrupts (ABI 0.81).
- The kernel grows by 4 KiB, to 684 KiB (hard limit 768), and the IOMMU's tables by 4 KiB, to 32 KiB with one disk driver.

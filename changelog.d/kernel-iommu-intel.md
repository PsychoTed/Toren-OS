### Kernel: with Intel VT-d a device reaches only its driver's memory

- A disk or USB driver with a bug, or one that has been taken over, could tell its device to read or overwrite the kernel. On computers with an Intel IOMMU the device now reaches the buffers that the kernel gave its driver, and nothing else. A device without a driver reaches nothing (ADR-0062, step 2).
- An access that is stopped is written in the log, `security` shows how many there were, and a device that goes on loses its driver.
- When a driver ends, the IOMMU confirms that its device is cut off before the memory is used again. So the memory of a device that cannot be reset is no longer lost until restart.
- `security` and `hwinfo` say whether the IOMMU is on, on for some devices, or off and why. `iommu=off` on the kernel's command line turns it off.
- Not done yet: AMD's IOMMU, and interrupts, which a device can still send freely. Integrated Intel graphics with an IOMMU of its own is left out. The security tier is still Basic.
- `sys_info` kind 17 has more fields (ABI 0.80).
- The kernel grows by 24 KiB, to 680 KiB (hard limit 768). The IOMMU's tables take 28 KiB of RAM with one disk driver, and nothing on a computer without an IOMMU. They have a line of their own in the budget.

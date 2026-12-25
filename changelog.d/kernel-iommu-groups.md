### Kernel: devices that reach each other are named, and a stuck device is reset

- With an IOMMU on, Toren asks PCI Express ports and chips to send everything through it, and the log names the devices that can still reach each other past it (ADR-0062, step 5).
- A device that does not stop when its driver has ended is reset, if it can reset itself, and can then have a driver again. Before, it was out of use until restart. This also works without an IOMMU.
- Not tried on a real computer.
- The kernel grows by 8 KiB, to 712 KiB (hard limit 768).
- `abi` said 0.80 although `sys_info` has had what came with ABI 0.81 since step 3. It says 0.81 now.

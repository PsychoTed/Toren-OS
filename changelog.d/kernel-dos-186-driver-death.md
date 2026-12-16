### Review findings DOS-186
- A boot driver (xHCI, AHCI, virtio-blk) that crashes is no longer silent: the kernel prints one line with the PCI address, program, pid, CPU vector, `rip` and, for a page fault, the address and its reason, and `hwinfo` shows "driver faulted: vector N rip=... addr=..." (or "driver exited: code N") for that controller (DOS-186).
- The process keeps where its fatal fault happened; the self-test `pci_drain_fault` now also checks that the recorded note names vector 6 and a `rip`.

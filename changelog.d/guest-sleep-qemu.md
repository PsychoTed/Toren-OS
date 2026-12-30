### Fixed: a virtual machine in QEMU could sleep although it had been woken (DOS-309)
- QEMU 8.2 without KVM forgets that no interrupt may come between `sti` and `hlt`. The kernel now keeps track of that itself there. Real processors are not affected.
- The self-test `virtual_machine` no longer depends on which of two threads comes first.

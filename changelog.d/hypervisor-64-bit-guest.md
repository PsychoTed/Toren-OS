### Kernel: hypervisor prototype
- The internal test guest starts in 64-bit mode with paging on, and CI runs it with QEMU's emulated AMD
  virtualization (`make test-virtual-guest-emulated`). Works on AMD CPUs that cannot flush the TLB by ASID.
- Fixed DOS-236: the AMD backend looked for the 64-bit mode bit of the code segment in the wrong place.

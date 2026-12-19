### Kernel: AMD #GP on return to user mode (DOS-203)
- `STAR` now gives `sysret` the user selector base with RPL 3 (0x1b), as Linux does. Intel CPUs
  force RPL 3 into the loaded selectors, but AMD CPUs load SS as written, so user programs ran
  with SS = 0x20 (RPL 0) after a system call, and the next `iretq` back to them after an
  interrupt took #GP(0x20) in ring 0. Seen in most boots under KVM on an AMD E2-9000e; never in
  QEMU TCG, which emulates the Intel behaviour. Fixes #456.

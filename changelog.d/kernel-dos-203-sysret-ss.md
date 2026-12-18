### Review finding DOS-203 (kernel)
- The system call return loads the kernel data selector into SS before `sysret`. AMD CPUs keep
  SS's old hidden attributes across `sysret`, so a thread resumed after an interrupt from user mode
  (null SS) returned to its program with an unusable SS, and the next `iretq` to it raised #GP(0x20)
  in ring 0. Seen in about half of the KVM boots on an AMD E2-9000e. Linux has the same workaround
  (`X86_BUG_SYSRET_SS_ATTRS`).

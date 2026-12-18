### Kernel: AMD #GP on return to user mode (DOS-203, under investigation)
- The system call return loads the kernel data selector into SS before `sysret`, as Linux does on
  AMD CPUs (`X86_BUG_SYSRET_SS_ATTRS`): AMD keeps SS's old hidden attributes across `sysret`.
  This alone did not stop the #GP(0x20) on `iretq` seen under KVM on an AMD E2-9000e.
- Test mode: a #GP, #NP or #SS in ring 0 also logs the return frame at the faulting stack pointer,
  the current SS and this CPU's GDT entries 0x20 and 0x28 (`exception_iret_frame`).

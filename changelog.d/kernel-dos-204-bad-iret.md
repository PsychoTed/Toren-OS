### Kernel: a fault on the return to user mode ends the program, not the system (DOS-204)
- A #NP, #SS or #GP in ring 0 on one of the two `iretq` instructions that return to ring 3
  (`irq_common`, first entry to user mode) is now handled like a fault in the program: the process
  ends with `Faulted(vector)` and a `USER_FAULT` event that carries the program's own `rip`,
  instead of a fatal `CPU_EXCEPTION`. Only when the frame being loaded returns to ring 3; the same
  fault on a return to kernel code still stops the system. As Linux's `fixup_bad_iret`.
- Self-test `user_faults` starts one program with SS = 0x20 (RPL 0, the state DOS-203 left behind on
  AMD) and expects `Faulted(13)` with the kernel still running.

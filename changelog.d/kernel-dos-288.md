### Review findings DOS-259 and DOS-288

- The driver VM's guest no longer ends under load in QEMU without KVM, which took the network with it. The cause is an
  error in QEMU: a CPU that loads floating point registers can undo a change to the first CPU's flags, and one of them
  turns nested paging on. Toren now keeps guests off the first CPU there. Real computers were never affected
  (docs/DRIVER_VM.md).

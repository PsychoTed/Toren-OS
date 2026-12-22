### Kernel: virtual machines for programs
- New calls `vm_create`, `vm_run` and `vm_interrupt` (ABI 0.51, ADR-0044): a program with a `vm-creator` capability can
  run a guest with one CPU, answer its device accesses and interrupt it. Still behind the feature `hypervisor`,
  which is off by default, and no program is given the capability yet.
- Revoking the guest's memory stops the guest before the revocation returns.
- Fixed DOS-245: a guest that used the last bytes of the address space could stop the kernel.

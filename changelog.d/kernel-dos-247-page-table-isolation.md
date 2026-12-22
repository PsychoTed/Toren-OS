### Kernel

- Page table isolation against Meltdown (DOS-247): on Intel CPUs that do not report `RDCL_NO`, programs run on page tables with only the kernel's entry code, tables and stacks. With PCID where the CPU has it. Other CPUs run as before.
- `security` and `hwinfo` show whether the CPU is open to Meltdown and whether the isolation is on.
- The self-test kernel measures what a system call costs (`syscall_cost`).

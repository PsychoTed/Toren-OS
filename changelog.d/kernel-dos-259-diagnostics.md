### Kernel: virtual machines

- When a guest ends because it reached outside its memory, the kernel now prints the guest's `rip`, `cr3` and the kind of access. The Linux guest did that once in a test, and the cause is not known (DOS-259).

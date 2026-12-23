### Kernel: a program that wakes keeps its address translations

- On Intel CPUs with page table isolation and PCID, a program's TLB entries were flushed each time it came back to a CPU, also when only the kernel had run there meanwhile. Now they are kept unless a program's mappings have changed since. Other CPUs work as before.

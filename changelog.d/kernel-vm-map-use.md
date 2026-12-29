### Kernel: memory that is a virtual machine's own
- `vm_map` is told whether the memory is the guest's own. Then it may hold code, and the kernel finds the guest's page tables and instructions there too. Memory that a program
  shares with a guest holds no code for it, as before (ADR-0071, docs/ABI.md).
- An access above 4 GiB where there is no memory, for instance because its owner has taken it back, gives the guest a general protection fault. Before, one program could end
  the whole virtual machine by taking back what it had shared.

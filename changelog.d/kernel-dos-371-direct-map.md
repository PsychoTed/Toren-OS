### The kernel's map of all memory begins at a random address

- Limine has placed it at random since 12.13.0 if it may, and now it may: knowing where the kernel is does not tell where the memory is mapped, and the
  other way round. The kernel reaches devices up to 4 TiB (ARM: 1 TiB) wherever the map begins. Before, a device above 4 GiB could be out of reach,
  depending on the address (DOS-371, #1351).
- It takes one page (4 KiB) for each 512 GiB that the CPU can address, 32 KiB at most.

### Kernel: hypervisor prototype
- A guest can no longer read or write the CPU's own model-specific registers (first part of DOS-238), nor
  drop the host's cache lines with `INVD`.

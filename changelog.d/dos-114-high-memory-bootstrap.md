### High memory at boot

- On x86, keep usable RAM at and above 4 GiB out of the frame allocator
  until the kernel has installed and checked its own writable direct map
  (DOS-114).

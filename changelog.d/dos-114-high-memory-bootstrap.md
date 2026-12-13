### High memory at boot

- On x86, keep usable RAM at and above 4 GiB out of the frame allocator
  until the kernel has installed and checked its own writable direct map
  (DOS-114).
- Verify usable ranges against writable, write-back direct-map leaves
  before using allocator metadata or free-list nodes. Check reclaimed
  ranges before releasing them.

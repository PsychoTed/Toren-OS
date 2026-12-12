### Kernel memory
- Reclaim ACPI frames after platform setup has copied the data it needs, and verify that the copies survive poisoning in self-test builds (DOS-045).
- Exclude conflicting firmware memory-map pages from allocation and allocator metadata (DOS-045).

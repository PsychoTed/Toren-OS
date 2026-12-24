### NVMe driver: a completion is never read half-written (DOS-223)
- The driver read the last part of a completion entry, which says that the entry is new, after the
  other parts. If the controller wrote the entry in between, the driver saw a new entry with old
  contents, took it for another command's and stopped using the disk. It now reads that part first.

### Docs: partition layer and foreign file systems

- docs/STORAGE_DRIVERS.md plans a user-space partition layer (GPT and protective MBR) between the
  storage driver and per-partition file system servers, on the existing block protocol with no
  kernel change. Foreign partitions are recognized but never changed without installer confirmation.
- Library choice: `gptman` (MIT OR Apache-2.0) in host tools now; `no_std` through upstream's
  sans-IO work, a fork or a small own read-only GPT parser for the partition layer.
- Order for foreign file systems: FAT32 first, then ext4 and NTFS read-only; write support much later.
- ROADMAP 0.6 mentions the installer's GPT layout and the partition layer.

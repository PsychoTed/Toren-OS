### Storage: partition layer in its own process (DOS-180)
- New user program `part-server` between the block driver and the file system servers. It reads
  the partition table (`user/gpt.rs`) and serves the unchanged block protocol endpoints `block`
  (`tfs-server`, or the installer in the install boot) and `block-ro` (`fsread`). Untrusted
  on-disk bytes are no longer parsed in the process that holds the DMA grant (#317).
- The block drivers (virtio-blk, AHCI, NVMe) now serve only whole-disk sectors over a new raw
  disk protocol (protocol 6, `user/disk-protocol.rs`, `user/disk-serve.rs`) to that one client.
  Clients' windows are passed on to the driver, so data is still copied once.
- The partition table is locked in normal use: outside the install boot (and the blank virtual
  test disk) the driver refuses every write to the GPT metadata zones, so a compromised partition
  server cannot rewrite the table. A GPT whose parts lie outside those zones is served read-only
  (new status `NONSTANDARD`).
- Release kernel unchanged in size (544 KiB); idle RAM 1328 KiB. The extra IPC hop per request
  is measured in the 0.6 performance gate.

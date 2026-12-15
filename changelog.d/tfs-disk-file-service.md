### TFS on the virtio-blk disk

- Block service (protocol 4, `user/block-protocol.rs`): `virtio-blk-driver` gets a `serve` mode
  and serves one client over an endpoint; data goes through a 64 KiB shared window the client
  creates and passes in `OPEN`. `READ`/`WRITE`/`FLUSH`/`DISCARD` with checked ranges on disk and
  window; the first device error marks the device failed and every later request gets `ERR_IO`.
- `tfs-server` uses a TFS `BlockDevice` over the block service. At boot it mounts the TFS pool on
  the disk, formats a disk that is empty (first and last 1 MiB zero) or marked
  `TOREN-SCRATCH-DISK`, and leaves any other disk untouched and keeps files in RAM, with a console
  warning. Pool UUIDs and the directory-hash salt now mix in RDRAND (TFS-026, #284, tracks the kernel
  entropy source).
- Kernel: at boot the file service starts `virtio-blk-driver` on the first virtio-blk function and
  connects it to `tfs-server`; boot waits until the server is ready, so its lines come before the
  shell. The boot line is now "Boot: file service started (tfs-server)".
- Tests: QEMU cases `tfs-disk` (two boots on one image: format and write, then mount and read back)
  and `tfs-disk-foreign` (a disk with an MBR signature stays byte-identical); host tests for disk
  classification, remount, the protocol range check and the heap of a disk pool (68 KiB peak at
  64 MiB and at 4 GiB).
- Fix DOS-169 (#286): the kernel read the `gui-demo` boot flag from bootloader memory after
  reclaiming it; it is now read with the other flags before the reclaim.

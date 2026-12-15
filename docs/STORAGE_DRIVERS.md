# Storage drivers (0.6 "Own disk")

Storage drivers are user-space programs on the driver ABI of
[ADR-0026](adr/0026-user-space-driver-abi.md). Order: virtio-blk (QEMU),
then AHCI, then NVMe. This file records what exists and the planned block
service between a driver and `tfs-server`.

## virtio-blk driver (`user/virtio-blk-driver`)

* Modern PCI transport only (vendor `1af4`, device `1042`). Transitional
  devices keep a legacy I/O BAR and are not assigned.
* The kernel admits the function as a second driver class next to xHCI.
  Before the grant it resets the device through `device_status`, turns bus
  mastering off, checks that no PCIe transactions are pending and resets it
  again, because firmware (OVMF) can leave it running. On retirement it
  resets the device before bus mastering is cleared and DMA is reclaimed.
  The kernel touches only the one `device_status` byte, after checking that
  it lies in a decoded memory BAR outside any MSI-X table or PBA.
* The driver maps the common, notify and device structures from the BARs,
  allocates one 32 KiB DMA region (virtqueue of 8 entries, request header,
  status byte, 16 KiB bounce buffer) and hands the device only the address
  the kernel returned. Features: `VERSION_1` required; `ACCESS_PLATFORM`
  and `FLUSH` accepted when offered; `RO` is honoured (writes refused).
* Own implementation instead of the `virtio-drivers` crate (0.13.0, MIT):
  that crate is about 13,000 lines with 145 `unsafe` occurrences and its
  `Hal` model gives buffers device addresses with `share()` and allocates
  DMA infallibly. Here only kernel-granted DMA pages have device
  addresses and allocation fails closed. The driver is about 600 lines,
  with `unsafe` limited to volatile MMIO and DMA access and the two
  bounce-buffer copies.
* Known limits: one request in flight; completion is polled with
  `yield_now`, because the kernel routes single-message MSI only and
  virtio-pci uses MSI-X (DOS-168). Modes: `serve` (the block service
  below, started at boot) and the QEMU self-test modes `selftest` and
  `selftest-abort`.
* Test: `virtio-blk-driver` in tests/run.sh. The driver reads a marker the
  host wrote in sector 0, writes and reads back sectors 1..=4 and the last
  sector, flushes and checks that requests past the end are refused. The
  host then checks that the image file holds the written pattern. A first
  run exits with the queue live, so retirement is tested too.

## Block service

The interface between a storage driver and `tfs-server`, in place of
`MemDevice`. It mirrors TFS's `BlockDevice` trait (`tfs/src/dev/mod.rs`):
read, write, flush and discard in 4 KiB blocks, and writes are durable
only after a successful flush. Protocol constants and the shared range
check: `user/block-protocol.rs`. Driver side: `user/virtio-blk-driver/src/serve.rs`;
client side: `user/tfs-server/src/block.rs`.

* **Transport:** an IPC endpoint (protocol 4) plus one shared memory object
  (the data window, 64 KiB to start) that the client creates and passes in
  `OPEN` (READ, WRITE, MAP, transferable; it must be exactly 16 pages).
  Requests carry only block numbers and window offsets, so the
  4 KiB IPC message limit does not limit transfers. The driver copies
  between the window and its DMA bounce buffer (16 KiB per device
  request); zero-copy (the client granting DMA-capable pages) is later
  work and needs an ABI change. Both sides touch the window through raw
  pointers only, never Rust references.
* **Requests** (reply op `OK` = 0, or `FAILURE` with a `u32` `ERR_*` code):
  * `OPEN(window)` → `u64 blocks`, `u32 block_size` (4096), `u32 flags`
    (`READ_ONLY`, `FLUSH`, `DISCARD`). One client per driver run: a
    second `OPEN` is refused with `ERR_BUSY`.
  * `READ(u64 block, u32 count, u32 window_offset)`
  * `WRITE(u64 block, u32 count, u32 window_offset)`
  * `FLUSH`
  * `DISCARD(u64 block, u64 count)` (range-checked no-op `OK` for now:
    virtio-blk `DISCARD` is not negotiated yet, and TRIM is advisory in
    TFS)
* **Checks in the driver (fail closed):** range against the disk with
  checked arithmetic (as `check_range` in TFS), window range, block size a
  whole number of device sectors, writes refused on a read-only device.
  A device error, timeout or `NEEDS_RESET` returns `ERR_IO`, marks the
  device `FAILED` and every later request gets `ERR_IO` (fail closed; no
  reset and retry yet). The client stops calling as well; TFS keeps its
  last committed state on disk, and the file service answers with errors
  until the next boot.
* **Authority:** the kernel creates the endpoint at boot
  (`kernel/src/fs.rs`), gives RECEIVE to the driver and SEND + GRANT only
  to `tfs-server`, and holds a sender of its own until the server exists.
  The driver never interprets block contents (TFS encrypts them), so a
  compromised driver can lose or corrupt data but not read plaintext.
* **Open questions:** queue depth above one and MSI-X completion (needed
  for the 0.6 performance gate); whether the window should become a
  per-request grant; driver restart and reset after `ERR_IO`; the AHCI
  and NVMe drivers use the same protocol.

## Which disk the file service uses

At boot the kernel starts `virtio-blk-driver` in `serve` mode on the first
modern virtio-blk function, if there is one, and then `tfs-server` with the
`block` endpoint. Boot waits (up to 20 s) until the server is ready, so its
console lines come before the shell. The server reads the first and last
1 MiB of the disk (`classify` in `user/tfs-server/src/service.rs`):

| Disk | What happens | Console |
| --- | --- | --- |
| TFS label in the first or last block | Mounted; never formatted, even if mounting fails | `mounted TFS volume 'home' from disk`, or a warning and RAM |
| Block 0 starts with `TOREN-SCRATCH-DISK` | Formatted | `the disk is marked as a Toren scratch disk: formatting it` |
| First and last 1 MiB all zero | Formatted | `the disk is empty: formatting it as a new TFS pool` |
| Anything else (partition table, file system, unknown data) | Left untouched; files in RAM | `WARNING the disk holds other data ... not using it` |

The ends cover partition tables (MBR, GPT and its backup) and the
signatures of common file systems. A disk with data only in the middle
and zeros at both ends counts as empty: in QEMU that means a fresh image.

**Requirement for real hardware:** the "blank ends" rule is for QEMU and
virtio-blk only. On real disks (AHCI, NVMe and any later driver) Toren
never formats a disk on its own, however empty it looks. It formats only
after the installer has shown the disk by model and size and the user
has explicitly confirmed formatting that disk. The `TOREN-SCRATCH-DISK`
marker is likewise a test aid and is not honoured on real hardware. A failed
format leaves a disk that is no longer empty and has no label, so it is
then left alone. Not yet done: encryption (0.6), the kernel entropy
source for the pool's UUIDs and directory-hash salt (TFS-026, RDRAND and
the clock for now), more than one disk.

Tests: `tfs-disk` (QEMU boots twice on one blank 64 MiB image: the first
formats it and writes `/a.txt`, the second must mount it and read the file
back without formatting) and `tfs-disk-foreign` (an MBR signature: the
server must use RAM and the image must be unchanged, checked by hash).
Host tests in `tfs-server` cover the classification, a pool surviving a
remount, the protocol's range check and the heap a disk pool needs (68 KiB
peak for 64 MiB and 4 GiB pools: TFS's memory does not grow with the
disk).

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
  virtio-pci uses MSI-X (DOS-167). Only the QEMU self-test modes
  (`selftest`, `selftest-abort`) exist; no boot path starts the driver yet.
* Test: `virtio-blk-driver` in tests/run.sh. The driver reads a marker the
  host wrote in sector 0, writes and reads back sectors 1..=4 and the last
  sector, flushes and checks that requests past the end are refused. The
  host then checks that the image file holds the written pattern. A first
  run exits with the queue live, so retirement is tested too.

## Block service (design, not implemented)

The interface `tfs-server` will use instead of `MemDevice`. It mirrors
TFS's `BlockDevice` trait (`tfs/src/dev/mod.rs`): read, write, flush and
discard in 4 KiB blocks, and writes are durable only after a successful
flush.

* **Transport:** an IPC endpoint (protocol 4) plus one shared memory object
  (the data window, 64 KiB to start) that the client creates and passes in
  `OPEN`. Requests carry only block numbers and window offsets, so the
  4 KiB IPC message limit does not limit transfers. The driver copies
  between the window and its DMA bounce buffer; zero-copy (the client
  granting DMA-capable pages) is later work and needs an ABI change.
* **Requests** (each reply is empty or an `ERR_*` code):
  * `OPEN(window)` → `u64 blocks`, `u32 block_size` (4096), `u32 flags`
    (`READ_ONLY`, `FLUSH`, `DISCARD`). One client at a time; a second
    `OPEN` is refused until the first client's endpoint is gone.
  * `READ(u64 block, u32 count, u32 window_offset)`
  * `WRITE(u64 block, u32 count, u32 window_offset)`
  * `FLUSH`
  * `DISCARD(u64 block, u64 count)` (no-op `OK` when unsupported, as TRIM
    is advisory in TFS)
* **Checks in the driver (fail closed):** range against the disk with
  checked arithmetic (as `check_range` in TFS), window range, block size a
  whole number of device sectors, writes refused on a read-only device.
  A device error, timeout or `NEEDS_RESET` returns `ERR_IO` and the driver
  stops accepting requests until it has reset the device; TFS then
  remounts, as it does after a failed commit today.
* **Authority:** the supervisor gives the endpoint only to `tfs-server`.
  The driver never interprets block contents (TFS encrypts them), so a
  compromised driver can lose or corrupt data but not read plaintext.
* **Open questions:** queue depth above one and MSI-X completion (needed
  for the 0.6 performance gate); whether the window should become a
  per-request grant; the AHCI and NVMe drivers use the same protocol.

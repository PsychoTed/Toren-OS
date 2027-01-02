# Storage drivers (0.6 "Own disk")

Storage drivers are user-space programs on the driver ABI of
[ADR-0026](adr/0026-user-space-driver-abi.md). Order: virtio-blk (QEMU),
then AHCI, then NVMe, then SD cards. This file records what exists and the planned block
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
  allocates one 512 KiB DMA region (virtqueue of 8 entries, request header,
  status byte, 496 KiB bounce buffer) and hands the device only the address
  the kernel returned. Features: `VERSION_1` required; `ACCESS_PLATFORM`
  and `FLUSH` accepted when offered; `RO` is honoured (writes refused).
* Own implementation instead of the `virtio-drivers` crate (0.13.0, MIT):
  that crate is about 13,000 lines with 145 `unsafe` occurrences and its
  `Hal` model gives buffers device addresses with `share()` and allocates
  DMA infallibly. Here only kernel-granted DMA pages have device
  addresses and allocation fails closed. The driver is about 600 lines,
  with `unsafe` limited to volatile MMIO and DMA access and the two
  bounce-buffer copies.
* Known limits: one request in flight. Completion arrives as MSI-X
  table entry 0 (queue vector 0), which the kernel routes to a
  notification; the driver blocks on it and does not poll (DOS-168).
  Configuration-change events stay unmapped. Modes: `serve` (the block service
  below, started at boot) and the QEMU self-test modes `selftest` and
  `selftest-abort`.
* Test: `virtio-blk-driver` in tests/run.sh. The driver reads a marker the
  host wrote in sector 0, writes and reads back sectors 1..=4 and the last
  sector, flushes and checks that requests past the end are refused. The
  host then checks that the image file holds the written pattern. A first
  run exits with the queue live, so retirement is tested too.

## AHCI driver plan

Implemented as `user/ahci-driver` (status at the end of this section). AHCI
is the SATA path for real hardware in 0.5 (TFS on a real disk) and for the
Surface Pro 2. Register and command
details follow the AHCI 1.3.1 specification; Linux `libahci` and FreeBSD
`ahci(4)` are behaviour references only.

* **Own minimal user-space driver** (`user/ahci-driver`), on the
  [ADR-0026](adr/0026-user-space-driver-abi.md) PCI, MMIO, DMA and
  MSI capabilities, serving the block protocol above like
  `virtio-blk-driver`. The kernel admits the function as a third driver
  class (PCI class `0x01`, subclass `0x06`, prog-if `0x01`). The driver
  maps the ABAR (BAR5) only through the scoped MMIO capability; bus
  mastering and DMA arming stay kernel operations.
* **Bring-up order:**
  1. BIOS/OS handoff through `BOHC` when `CAP2.BOH` is set (request
     ownership, wait for the BIOS to release it, with a timeout and a
     logged warning, as for the xHCI handoff).
  2. Set `GHC.AE` before touching any other register or port.
  3. Read `CAP` (port count, command slots, `S64A`) and `PI` (implemented
     ports); only ports set in `PI` are used.
  4. Per port: stop it (clear `PxCMD.ST` and `PxCMD.FRE`, wait until
     `PxCMD.CR` and `PxCMD.FR` read zero, with timeouts), point `PxCLB` at
     a 1 KiB-aligned command list and `PxFB` at a 256-byte received-FIS
     area, clear `PxSERR` and `PxIS`, start `FRE` then `ST`.
  5. A device is present only when `PxSSTS.DET` = 3 and the signature is
     an ATA disk; ATAPI, port multipliers and empty ports are skipped.
  6. `IDENTIFY DEVICE` (`0xEC`) for model, serial, size (48-bit LBA
     required) and logical/physical sector size; the model and size are
     what the installer shows before it may touch the disk.
  7. I/O with `READ DMA EXT` (`0x25`) and `WRITE DMA EXT` (`0x35`) through
     a PRDT in a 128-byte-aligned command table; `FLUSH CACHE EXT`
     (`0xEA`) for `FLUSH`. NCQ, TRIM (`DATA SET MANAGEMENT`) and more than
     one command slot come later.
* **Completion:** polling first (one command in flight, as
  `virtio-blk-driver`), then the MSI/MSI-X path from DOS-168. Every wait
  has a timeout; an error or timeout ends in `ERR_IO` and the fail-closed
  rule of the block service.
* **DMA addressing:** when `CAP.S64A` is 0 every DMA structure and buffer
  must lie below 4 GiB. That is the conservative default on old
  hardware, so the driver asks the DMA capability for 32-bit memory
  unless `S64A` is set.
* **ARM later:** cache maintenance and barriers for non-coherent DMA
  belong in the DMA capability layer, not in the driver; MMIO is mapped
  Device-nGnRnE.
* **Crates checked:** `ahci-driver` 0.2.2 and `ax-driver-block` 0.3.14
  (both Apache-2.0, from rcore-os/tgoskits, ArceOS) are reference only.
  Their `dma_api` model hands out device addresses for arbitrary buffers
  and does not fit the kernel-granted DMA capability, the same reason
  `virtio-drivers` was not used.

**Status (implemented):**

* Kernel (`kernel/src/arch/pci_ahci.rs`, `DriverClass::Ahci`): at
  assignment MSI-X is left off, the BIOS/OS handoff runs (25 ms, 2 s more
  while the BIOS sets `BB`; then ownership is forced with a warning), bus
  mastering is turned off and the HBA is reset (`GHC.HR`, 1 s). Retirement
  resets the HBA again, which stops every port and all DMA, before bus
  mastering goes off. DMA limit 1 MiB per assignment, as for virtio-blk.
* Driver: steps 2 to 7 above. Ports come up in parallel (1 s for links; a
  port with no device at all counts as empty after 200 ms); a disk gets up
  to 10 s to clear BSY after spin-up. Ports other than the one in use are
  stopped again. Completion is the controller's MSI through
  `pci_irq_bind`; a controller without MSI or MSI-X is polled. Every
  command has a 5 s timeout, a flush 15 s (DOS-272, as in the virtio-blk
  and NVMe drivers); errors print `PxIS`, `PxTFD` and `PxSERR`.
  Logical sectors of 512 and 4096 bytes are accepted (IDENTIFY words 106,
  117-118); `FLUSH CACHE EXT`, or `FLUSH CACHE` when EXT is missing.
* The driver reports each disk's model, serial and size. It reports no
  `FLAG_AUTO_FORMAT`, so `tfs-server` never formats an AHCI disk (see
  below); it mounts an existing TFS pool or keeps files in RAM.
* Boot: without a virtio-blk disk, the kernel starts the driver in
  `serve` mode on each AHCI controller in turn (at most four) until one
  serves a disk; a driver that finds no ATA disk exits with code 4.
  Storage controllers in IDE or RAID mode get the console hint from the
  section below.
* Tests: `ahci-driver` (q35's own AHCI controller with the boot CD on
  ATAPI, a foreign disk and a marked scratch disk: identify, write, read
  back, flush, out-of-range refusal, one interrupt per command, the foreign
  disk's hash unchanged, every port stopped after retirement),
  `tfs-disk-ahci` (a pool formatted through virtio-blk is mounted through
  AHCI on the next boot) and `tfs-disk-ahci-blank` (a blank SATA disk is
  not formatted and stays unchanged).
* An ABAR smaller than 4 KiB (2 KiB on many Intel chipsets) is granted as
  the whole page that holds it, only when nothing else is in the rest of
  that page (DOS-176, decided by John 2026-12-16): no other BAR or ROM of any
  PCI function, no memory the firmware describes (any memory-map entry,
  reserved included), no MSI-X structure, and the whole page inside the
  upstream bridge windows. Otherwise the mapping is denied. The driver reads
  BAR5 to find the ABAR's offset in the page. Boot logs each sub-page BAR of
  a driver-class function. The kernel logs every grant or denial of a
  sub-page BAR, with the rule and what lies in the page (#308), for example
  `PCI: 0000:00:1f.2 BAR5 (2048 bytes at 0xf7d36000) page 0xf7d36000 denied:
  sub-page BAR shares its page with firmware-described memory [memmap
  reserved 0xf7d36800..0xf7d37000]`. `ahci-driver` then ends with one
  `ahci: result:` line (`OK port N model=... size=...`, `no ATA disk` or
  `FAIL ...`), and the kernel's `Disk: AHCI <BDF> ...` line names the
  controller.
* Every ATA disk on the controller is served, at most 8, each with DMA
  pages of its own and one command in flight ("Which disks are served"
  below).
* Not yet: NCQ, TRIM, hotplug, error recovery (a
  failed command fails the device closed, as in the block service),
  port multipliers and ATAPI.

### IDE/ATA and RAID mode

Legacy IDE (parallel ATA, or a SATA controller in IDE emulation) is
deferred and optional ("later, opt-in"). AHCI became the common default
around 2007-2009, so skipping IDE mainly leaves out machines from before
about 2008. If a SATA controller runs in IDE/legacy mode (class `0x01`,
subclass `0x01`) or RAID mode (subclass `0x04`), Toren detects it and
shows a clear hint: switch the SATA mode to AHCI in the firmware setup.
The hint also warns that switching can stop an existing Windows
installation from booting unless Windows is prepared for the switch
first.

**Open question (for a later discussion with John):** whether IDE support
is worth adding at all, and if so as a separate opt-in driver or not.

## NVMe driver plan

The third block driver, on the same driver ABI and block service as
virtio-blk and AHCI. Read-only on real hardware first (ROADMAP 0.6).

* **Own implementation.** The `nvme` crate (0.2.2, MIT/Apache-2.0, about
  1,200 lines) was read line by line and is a reference only: it waits for
  `CSTS.RDY` and for every completion in unbounded spin loops, never checks
  `CSTS.CFS`, allocates DMA infallibly through its `Allocator` trait and
  only polls. Redox `nvmed` (MIT) and the NVM Express Base Specification
  2.x are the other references. Expected size: like `ahci-driver`.
* **Kernel (driver class `Nvme`, class `01:08:02`, BAR0).** Before the
  grant the kernel turns MSI-X off, disables the controller (`CC.EN` = 0,
  then waits up to `CAP.TO` for `CSTS.RDY` = 0), turns bus mastering off,
  checks that no PCIe transactions are pending and disables it again.
  Clearing `CC.EN` deletes every I/O queue, aborts outstanding commands and
  stops DMA. A controller that is still enabling (`CC.EN` set, `RDY`
  clear) first gets `CAP.TO` to become ready, as FreeBSD and Linux do,
  because some controllers hang otherwise; after `CSTS.CFS` that wait is
  skipped. Retirement disables the controller the same way. DMA limit
  1 MiB, as for the other block drivers. `pci_nvme.rs` is pure and
  model-tested (selftest in `pci::test_scan`).
* **Driver (`user/nvme-driver`).** Admin queue, Identify Controller, the
  first active namespace (512 or 4096-byte LBA format, no metadata; a
  WARNING line names the others, which are not used), Set
  Features Number of Queues, one I/O queue pair of 8 entries, one command
  in flight, or up to 7 for a request over 112 KiB (or `MDTS`): it is split, and
  the disk works on the parts at the same time. PRP1/PRP2 plus a PRP list for each of them.
  One DMA grant of 128 pages (the bounce buffer has 448 KiB; the kernel
  grants power-of-two counts). Completion is MSI-X entry 0 (QEMU's NVMe
  has only MSI-X) or MSI, polling if there is none. Every wait has a
  timeout; `CSTS.CFS`, a timeout or a completion for another command
  fails the disk closed, as in the block service. `unsafe` is limited to
  volatile MMIO and DMA access and the bounce-buffer copies. QEMU case
  `nvme-driver`: an abort run (exits with live queues; retirement must
  disable the controller and mask MSI-X) and a full run (blocks 1-4, a
  64 KiB PRP-list transfer, the last block, flush, range checks, read-only
  refusal, one interrupt per command; the host checks the image). The kernel
  starts the driver at boot (the install boot included) when the search reaches NVMe (see
  "Which disks are served"); QEMU case `foreign-fs-mbr-nvme`
  reads the foreign file systems of an MBR disk through it and checks that
  not one byte changed.
* **Writes.** The driver serves the disk writable in `serve` and `install`
  mode, as the AHCI driver does; what may be written is decided above it.
  The partition server serves the Toren TFS partition writable and foreign
  partitions read-only (FAT/exFAT only through `block-fat`), and the table
  fence in `user/disk-serve.rs` refuses writes to the GPT areas outside the
  install boot. Write requests larger than the 448 KiB bounce buffer
  are split. Flush is sent only when the controller reports a
  volatile write cache (`VWC`); without one a completed write is already on
  the media (as Linux). The install boot starts the NVMe driver too, so the
  installer can install onto an NVMe disk (QEMU case `install-nvme`: the
  Windows-like disk of `install-ahci` behind an NVMe controller, installed,
  then booted twice from the disk alone, writing and reading through the
  driver). `foreign-fs-mbr-nvme` now also writes and restores its FAT and
  exFAT partitions through `block-fat`.
* **Shutdown notification.** Before the controller is disabled it gets a
  normal shutdown notification (`CC.SHN` = 01) and time to report it done
  (`CSTS.SHST`), so it writes its cache and mapping tables to flash and does
  not count an unsafe shutdown. The driver does this when it stops (timeout
  from `RTD3E`, 5 to 60 s as Linux); the kernel does it at every retirement
  (driver exit or fault, power-off, restart), with a fixed 10 s bound since
  it does not read Identify. Model-tested in `pci_nvme::test_shutdown`.
* **Not yet:** Dataset Management (deallocate) for discard: the raw disk
  protocol has no discard yet, and it is needed before the 0.6 wear
  measurements. No test on real NVMe hardware yet.
* **Which disk.** See "Which disks are served" below. A
  controller whose driver ended without a disk is retired (shutdown, reset,
  DMA reclaim) before the next one is
  prepared, since both use the kernel's single PCI register window
  (DOS-201; this replaced a 2 s retry on `Busy`).

## Block service

The interface between a storage driver and `tfs-server`, in place of
`MemDevice`. It mirrors TFS's `BlockDevice` trait (`tfs/src/dev/mod.rs`):
read, write, flush and discard in 4 KiB blocks, and writes are durable
only after a successful flush. Protocol constants and the shared range
check: `user/block-protocol.rs`. Server side: `user/block-serve.rs` in the partition server
(`user/part-server`, "Partition layer" below), which reaches the driver through the raw disk
protocol; client side: `user/tfs-server/src/block.rs`.

* **Transport:** an IPC endpoint (protocol 4) plus one shared memory object
  (the data window) that the client creates and passes in
  `OPEN` (READ, WRITE, MAP, transferable; 16 or 224 pages are used of it).
  Requests carry only block numbers and window offsets, so the
  4 KiB IPC message limit does not limit transfers. The driver copies
  between the window and its DMA bounce buffer (448 KiB per device
  request, 128 KiB for AHCI, where longer ones are read slower, 64 KiB for USB disks and SD cards); zero-copy (the client granting DMA-capable pages) is later
  work and needs an ABI change. Both sides touch the window through raw
  pointers only, never Rust references.
* **Requests** (reply op `OK` = 0, or `FAILURE` with a `u32` `ERR_*` code):
  * `OPEN(window)` → `u64 blocks`, `u32 block_size` (4096), `u32 flags`
    (`READ_ONLY`, `FLUSH`, `DISCARD`), `u32 most` (the bytes that the disk is given at once). One client per driver run: a
    second `OPEN` is refused with `ERR_BUSY`.
  * `READ(u64 block, u32 count, u32 window_offset)`
  * `WRITE(u64 block, u32 count, u32 window_offset)`
  * `FLUSH`
  * `DISCARD(u64 block, u64 count)` (range-checked no-op `OK` for now:
    virtio-blk `DISCARD` is not negotiated yet, and TRIM is advisory in
    TFS)
  * Install mode only (the driver's `install` argument, given by the kernel
    only in the "Install Toren OS" boot, docs/INSTALLER.md): `ERASE(u64
    sectors)` zeroes the partition table after checking the disk size the
    user confirmed; then `OPEN(window, u32 part)` serves the new EFI system
    partition (1), Toren partition (2) or system slot A or B (3, 4), and may be
    repeated; `TABLE` writes the new GPT and reads it back. Outside install
    mode, or before `ERASE`, they get `ERR_DENIED`. Nothing is served in
    install mode until `ERASE`, which may also say where Toren's part ends, or
    `PLACE`.
  * Install mode, beside other partitions (docs/INSTALLER.md, "Beside another
    system"): `SPACE` says how large the largest free space is, or why there is
    none to use, and `PLACE(u64 last, u32 checksum)` takes it instead of `ERASE`,
    if the table still has that checksum. `TABLE` then adds four entries to the
    table that is there (`gpt::add`) and changes none.
  * Update mode only (the partition server's `update` argument, in the "Update
    Toren OS" boot, docs/INSTALLER.md): `OPEN(window, u32 part)` serves the same
    partitions on a disk with exactly the installer's layout, the Toren
    partition read-only, and the slot that the start menu starts read-only as
    well. On a disk from before the slots, parts 1, 3 and 4 are the pieces
    that its system partition is divided into, 5 is that whole partition
    read-only, and `TABLE` converts the table (`gpt::convert`: one copy is
    valid at any time, the Toren partition's entry is copied byte for byte).
    On any other disk `OPEN` gets `ERR_NO_VOLUME`. `ERASE` gets `ERR_DENIED`,
    and so does `TABLE` on a disk that already has slots. `DESCRIBE` says which
    kind of disk it is (`UPDATE_*`).
  * `MOUNTED`, from `tfs-server` when the pool on the disk is mounted or
    unlocked: one of the two signs that a new version of the system on trial
    works (docs/INSTALLER.md, "Two system slots"). The other is a notification
    (`boot`) from the kernel.
* **Checks in the partition server and again in the driver (fail closed):** range against the partition and the disk with
  checked arithmetic (as `check_range` in TFS), window range, block size a
  whole number of device sectors, writes refused on a read-only device.
  A device error, timeout or `NEEDS_RESET` returns `ERR_IO`, marks the
  device `FAILED` and every later request gets `ERR_IO` (fail closed; no
  reset and retry yet). The client stops calling as well; TFS keeps its
  last committed state on disk, and the file service answers with errors
  until the next boot.
* **One sector that cannot be read does not stop the disk (DOS-360):** a disk that says so itself (virtio-blk status 1 of a
  read, an ATA task file error, NVMe's media errors, SCSI's sense key 3) answers the next request as before. The driver says
  `WARNING`, the request gets `ERR_UNREADABLE` and nothing in its window is good. A file whose blocks cannot be read is lost, the
  others are not. After 32 such reads in a row (`UNREADABLE_MAX`, `user/disk-serve.rs`) it is a bad disk, and it is stopped. A
  write or a flush that fails, a timeout and a device that does not come back still stop it at once, and so does everything that
  an SD card reports. The partition table has to be readable. Swap stops as a whole when a page of it cannot be read. The
  QEMU cases `unreadable-virtio`, `-ahci` and `-nvme` have such a sector in the middle one of three files; the USB driver's part
  has no case.
* **Authority:** the kernel creates the endpoint at boot
  (`kernel/src/fs.rs`), gives RECEIVE to the partition server and SEND +
  GRANT only to `tfs-server`, and holds a sender of its own until the
  server exists.
  The driver never interprets block contents (TFS encrypts them), so a
  compromised driver can lose or corrupt data but not read plaintext.
* **Two requests at once:** the large window is two halves of 448 KiB, and the file service has a thread of its own for the second
  (docs/TFS.md, "Speed"). The partition server still does one request at a time, so what is gained is that the disk works while the file
  service checks and decrypts, and while the next request is on its way.
* **Open questions:** several requests from different programs at once (the file service has one lock); the latency the extra IPC hop through the partition
  server adds (not measured yet, part of the same gate); whether the window should become a
  per-request grant; driver restart and reset after `ERR_IO`; the AHCI
  and NVMe drivers use the same protocol.

## SD cards

`user/sdhci-driver` drives the card in a standard SD host controller ("SD Host Controller
Simplified Specification", SD Association): the slot of the Raspberry Pi 5, and card readers that are such a
controller on PCI (class `08:05`; many laptops have readers of another kind, on USB or with registers of their own).

* **Kernel (driver class `Sdhci`, BAR0).** Bus mastering off and a software reset before the grant, the same reset
  when the driver ends. `pci_sdhci.rs` is pure and model-tested.
* **Driver.** Turns the card's power off for 10 ms and on again, because a card keeps 1.8 V signals and its mode
  through anything else. Identifies the card (SD version 1 and 2, up to 2 TB), four data lines and high speed (50 MHz) where
  both sides have them, 64 KiB per command through a bounce buffer with ADMA2. A read or write whose data
  arrived damaged is tried three times. Every write waits until the card says it is stored, so `FLUSH` has nothing left
  to do. Completion is the controller's interrupt, or looking at it without one (QEMU's controller has only the old line
  interrupts; see [Without an interrupt](#without-an-interrupt)).
* **Not done:** the faster modes with 1.8 V signals (they need tuning and a voltage switch outside the controller), eMMC,
  noticing that a card is taken out while Toren runs (the next request fails, and the driver stops).
* **On the Raspberry Pi 5** the slot is not on PCI. The kernel gives it a PCI function as it does RP1's USB controllers
  ([AARCH64.md](AARCH64.md)).
* **Tests:** `sdhci-driver` (a small card on x86-64, a large one on aarch64) and, on aarch64, `tfs-disk-sd`: two boots
  with a card laid out as `tools/pi5-image.sh` does it; the second must find the first one's file.

## Without an interrupt

Some controllers have neither MSI nor MSI-X: the SATA controller of an HP 17-ak0xx (AMD FCH `1022:7904`) and many SD
hosts. Toren does not route the old line interrupts (INTx) to drivers, so the driver looks at the controller until the
command is done. `user/pace.rs`, shared by the AHCI, NVMe and SD drivers, sleeps between the looks: not at all during the
first 50 µs, and then an eighth of the time that has passed, at most 2 ms. A wait gets at most an eighth longer, for a fast
disk and for a slow one, and the processor is free meanwhile. Waits that never have an interrupt (a link that comes up,
a card that stores what it got) go the same way.

Measured in QEMU with a SATA disk held to 100 requests a second and its interrupt left out, 100 reads: 2,079 looks
instead of 237,694, in the same time (937 and 939 ms). On a disk without a limit: 289 looks instead of 709, and not slower.

## USB disks

`xhci-driver` serves a USB disk (Bulk-Only Transport, SCSI) in two ways:

* **`storage <n>`**, for `log save` and update files: the driver of the keyboard and mouse is stopped first, and this one has the
  controller for itself.
* **`keyboard disk=...`**, when Toren itself is on a USB disk (docs/INSTALLER.md, "On a USB disk"). A computer usually has one
  xHCI controller, and one driver has it, so keyboard, mouse, network adapter and disk are served at the same time.

The disk then has a thread of its own (`target/endpoint0/disk.rs`). It runs the ordinary disk service (`disk-serve.rs`), rings
the doorbell of its own endpoints and waits for its own transfers. The event ring and the command ring belong to the main loop, which
leaves the end of a transfer in a mailbox (`mailbox.rs`) and does what only it can do, such as the recovery after a STALL. So a slow
disk never holds up a key.

The kernel says in the driver's argument which disk it wants (`choose.rs`): the one with a certain partition, any but the one with
a certain identity, or only that one ("Set up Toren OS on this stick"). The driver compares 16 bytes at fixed places of the first 64 KiB with it and interprets nothing. Everything else
about the table is the partition server's work, as for every disk. It never guesses: with two disks to choose from it uses none.

Disks over 2 TiB use the 16-byte commands. Each disk has a page for its rings, at most 8 disks on a controller. One command at a time, 64 KiB each.

Not done: UASP, bursts on USB 3 (a transfer waits for each packet's answer), and a second USB disk while Toren runs from one.

## Which disks are served, and which one has the files

With `disk=usb` only a USB disk, and no other driver is started. Otherwise
Toren sees every disk in the computer:

* **One driver, several disks.** The kernel starts a driver in `serve` mode on
  each controller, in the order virtio-blk, AHCI, NVMe, SD. An AHCI driver
  serves every ATA disk on its controller on one endpoint. It raises the
  notification `found-disks` before it serves, one bit for each disk, and the
  kernel then makes a sender with a badge for each: badge n reaches disk n
  only. The other drivers have one disk each. The kernel handles at most 16
  disks.
* **One partition server for each disk.** It reads the table and looks, without
  writing, for what the start needs. It answers the kernel in the
  notification `found`: that it has looked, whether the disk has Toren's
  files, and whether it has the start partition that this start came from.
* **The kernel chooses.** The disk with that start partition is used, so with
  Toren on two disks each starts with its own files. When Toren was not
  started from a disk (the ISO), it is the first disk that has Toren's files,
  and without one the first disk. The search ends as soon as the answer is certain.
  The other partition servers, and drivers that serve no chosen disk, are
  ended.
* **In the install boot nothing is chosen.** `installer` gets the endpoint of every
  disk, `block`, `block2` and so on (docs/INSTALLER.md, "Several disks").

Boot waits (up to 20 s) until the server is ready, so its
console lines come before the shell.

Before it serves, the partition server reads the disk's partition table (the
partition layer, below). TFS lives only in a GPT partition of Toren's own
type, and the server only ever sees that partition:

| Disk | What happens | Console (`part-server`, then `tfs-server`) |
| --- | --- | --- |
| GPT with a Toren TFS partition, table intact | That partition is served | `GPT with N partition(s); serving partition K (Toren TFS, ...)` |
| The same, but the table was made for a smaller disk (an image copied to a larger card) | Served; the space after the table's end is not used | `the partition table was made for a smaller disk` |
| The same, but primary or backup GPT damaged, the two differ, or no protective MBR | Served read-only until the table is repaired | `WARNING the partition table is not intact (...)` |
| GPT without a Toren partition | Not served; files in RAM | `none of them Toren's: not serving the disk` |
| MBR without GPT | Listed by `lsblk`, not served to `tfs-server`; readable by `foreign` | `MBR partition table without GPT ...` |
| Damaged GPT (no valid header with a valid entry array, overlapping entries) | Not served | `WARNING damaged partition table (...)` |
| No table, first and last 1 MiB zero or block 0 `TOREN-SCRATCH-DISK` (virtio-blk only) | A GPT with one Toren partition is written when the file service opens the disk, so only on the chosen disk; then the partition is formatted | `blank virtual test disk: writing a GPT with one Toren partition` |
| No table on a real disk (AHCI) | Not served, never partitioned | `Toren never writes one to a real disk on its own` |
| No table and other data (virtio-blk) | Not served | `no partition table, and the disk is not blank` |

Inside the served partition the server then reads its first and last
1 MiB (`classify` in `user/tfs-server/src/service.rs`):

| Partition | What happens | Console |
| --- | --- | --- |
| TFS label in the first or last block | Mounted; never formatted, even if mounting fails | `mounted TFS volume 'home' from disk`, or a warning and RAM |
| First and last 1 MiB all zero (virtio-blk only) | Formatted | `the disk is empty: formatting it as a new TFS pool` |
| Blank, on a real disk (AHCI) | Left untouched; files in RAM | `WARNING the disk looks empty, but Toren never formats a real disk on its own` |
| Read-only (damaged table) and blank | Left untouched; files in RAM | `WARNING the disk is empty but read-only` |
| Anything else | Left untouched; files in RAM | `WARNING the disk holds other data ... not using it` |

A disk with data only in the middle and zeros at both ends counts as
empty: in QEMU that means a fresh image.

**Requirement for real hardware:** the "blank ends" rule is for QEMU and
virtio-blk only. On real disks (AHCI, NVMe and any later driver) Toren
never formats a disk on its own, however empty it looks. It formats only
after the installer has shown the disk by model and size and the user
has explicitly confirmed formatting that disk. The `TOREN-SCRATCH-DISK`
marker is likewise a test aid and is not honoured on real hardware. The
same holds for partition tables: the driver writes one only to a blank
virtio-blk disk, never to a real one. This is enforced in code:
`Disk::auto_format` is true only in `virtio-blk-driver`, the block service
writes a table only when it is, and only `virtio-blk-driver` sets
`FLAG_AUTO_FORMAT` in its `OPEN` reply, without which `tfs-server` formats
nothing. A failed
format leaves a disk that is no longer empty and has no label, so it is
then left alone. The pool's UUIDs and directory-hash salt come from the kernel's random
generator (`random_fill`, syscall 36, TFS-026). Not yet done: encryption
(0.6).

Tests: `tfs-disk` (QEMU boots twice on one blank 64 MiB image: the first
writes a GPT, formats the Toren partition and writes `/a.txt`, the second
must mount it and read the file back without formatting; `sgdisk -v` must
accept the table), `tfs-disk-foreign` (an MBR signature: the server must
use RAM and the image must be unchanged, checked by hash), `tfs-disk-gpt`
(an image made by `sgdisk` with an EFI system and a Windows partition full
of data and an empty Toren partition: two boots as in `tfs-disk`, the
`lsblk` listing, and not one byte outside the Toren partition may change)
and `tfs-disk-gpt-backup` (the same image with a damaged primary header:
the backup is used, the partition is served read-only, the image stays
unchanged; it boots with BIOS, because OVMF restores a damaged primary GPT
from the backup itself, as the UEFI specification asks, before Toren
sees it). `tests/gpt_disk.py` builds and checks these images.
Host tests in `tfs-server` cover the classification, a pool surviving a
remount, the protocol's range check and the heap a disk pool needs, also
when it is full (TFS.md, "Memory at mount").

## Partition layer and foreign file systems

The first version is implemented (2026-12-16) and runs in its own process
since DOS-180 (2026-12-18); FAT32 and the other file system servers are
not. Toren needs the layer to share a disk with an EFI system partition or
with other operating systems:

```
block driver (virtio-blk, AHCI, NVMe, SD): DMA grant, sectors only (user/disk-serve.rs)
  ^ disk: raw disk protocol 6 (user/disk-protocol.rs), one client
part-server: user/gpt.rs + user/block-serve.rs, no DMA grant
  ^ block: the Toren partition (tfs-server, or the installer in the install boot)
  ^ block-ro: the other partitions, read-only (fsread)
```

* **User space only.** The partition layer is user-space code
  (`user/gpt.rs`, used by `user/block-serve.rs` in `user/part-server`). Block numbers in the
  block protocol (version 2) are relative to the served partition: the
  block service range-checks a request against the partition's size and,
  after adding the partition's offset with checked arithmetic, against its
  end again, so a file system server cannot reach outside its partition.
  A file system server does not know whether a partition layer exists.
* **Where it runs (DOS-180, #317):** in `part-server`, its own process,
  never in the driver. The driver holds the DMA grant and parses nothing:
  it serves whole-disk sectors on the `disk` endpoint (protocol 6:
  `INFO`, `ATTACH`, `READ`, `WRITE`, `FLUSH`), range-checked against the
  disk, to one client. The kernel starts the partition server once the
  driver serves, with SEND + GRANT on `disk`, RECEIVE on `block` and,
  outside the install boot, on `block-ro`; it never parses untrusted bytes
  with a DMA grant. A parser bug can lose or corrupt data on this disk but
  cannot reach memory through the device. The parser still has no
  `unsafe`, no allocation, one sector of buffer, checked arithmetic, and
  host tests with hostile headers and random bytes.
* **Changing a table.** `gpt::edit` makes one change, a new partition in a free space or one that goes, in a table that is intact and still the one
  that the person was shown. Every other entry stays byte for byte. The backup copy is written first, so after a power cut one copy is
  whole, and `half_edited` and `mend` finish or undo the change. Only the installer's boot and the disk manager can ask for it (`CREATE`, `DELETE`, `EMPTY`, `MEND`).
* **Volume names.** `LABEL` gives the name that a person gave the volume in a
  partition, for the lists that people choose from. `user/volume-label.rs`
  reads it from FAT, exFAT, NTFS, ext2/3/4, btrfs, XFS, LUKS 2 and Linux swap, and
  recognizes BitLocker, whose name is encrypted, with a bounded number of reads, and it is only text to show: control characters become `?`, and
  nothing is decided from it.
* **No extra copy.** A client's window is passed on to the driver
  (`ATTACH` into a slot: 0 the partition server's own scratch window for
  the table, 1 `block`, 2 `block-ro`, 3 `block-fat`, 4 `block-slot`, 5 `block-manage`, 6 `block-swap`), so data is copied once, between the DMA buffer and the
  client's window, as before. The cost is one IPC round trip more per
  request; it counts in the 0.6 performance gate.
* **Per-partition write rights.** `block` reads and writes the Toren
  partition (block numbers relative to it), `block-ro` reads any other
  partition and writes none, and `block-fat` (2026-12-18) reads and writes
  one FAT or exFAT partition at a time, in disk sectors, opened by number as
  on `block-ro`. `block-fat` opens a partition only when the disk is
  writable, the table is intact (an MBR, or a GPT with no status bits),
  the type is GPT Microsoft basic data or MBR FAT12/16/32 or 0x07, the
  first sector is a FAT or exFAT boot sector (`gpt::fat_boot_sector`:
  NTFS and BitLocker are refused even under the same type), and no part of
  it lies in the table's zones; else `ERR_DENIED` (`ERR_READ_ONLY` on a
  read-only disk). Never the EFI system partition (it holds Windows' and
  other systems' boot files; only the installer writes Toren's), Toren's
  partition, ext or NTFS. `ERASE` and `TABLE` are always refused there.
  The kernel creates it with `block-ro` (never in the install boot) and
  keeps a sender (`fs::fat_grant`) for the user shell, which passes it to
  `fsread` only for `foreign put/mkdir/rm` (the typed command is the
  confirmation; [FOREIGN_FS.md](FOREIGN_FS.md), "Writing FAT"), and for the
  test cases (`fatcheck`, `fatdeny`).
* **The other system slot.** `block-slot` (2026-12-24, ADR-0058 step 3) reads the system slot that Toren was not started from,
  and writes it between `BEGIN` and `OFFER`, for `updater` only. `START` says which number the start partition has. The kernel creates it when Limine said which
  partition the kernel came from, and the partition server refuses everything on it when that is not a slot of this disk. See
  [INSTALLER.md](INSTALLER.md), "Update files".
* **The boot settings.** `block-conf` (2026-12-28, ADR-0028) reads and changes `lang`, `keymap`, `cards`, `threads` and `barrier` in `toren/boot.conf`, for `settings-server`
  only. It takes a key and a value of at most eight letters and digits, no sector numbers. The file's 512 bytes are written once, in place, so a
  power cut leaves the old or the new one. It exists as `block-slot` does, and is refused when the file is not as the installer writes it.
* **The table key** (2026-12-31, [ADR-0078](adr/0078-disks-are-changed-from-the-desktop.md)). A call on `disk` whose badge has `TABLE_KEY` beside the disk's number may write the table's sectors in any
  boot. Only the kernel can make such a badge, and only `disk-manager` gets it. On `block-manage`, and on `block` of a partition server that was started in the mode `manage`, each of the four operations that change the
  table takes one capability, the key. The partition server puts a random number in its scratch window and asks the driver for it with `PROOF` through the key: only the driver of its own disk, asked with that
  disk's key, has the answer. It uses the key for its own writes during this one change, and closes it. Everything that Toren runs from is refused with `ERR_BUSY`, and
  programs that have something else open in the area are cut off first.
* **The table is locked in normal use.** The driver refuses every write
  that touches the GPT metadata zones (sectors `0..2 + 16 KiB/sector`: the
  protective MBR, primary header and a standard entry array; the last
  `1 + 16 KiB/sector`: the backup array and header) unless it runs in
  install mode, which the kernel gives only in the "Install Toren OS" and
  "Update Toren OS" boots, or the disk is a virtual test disk (virtio-blk, which gets a GPT
  when blank). The refusal is `ERR_DENIED` with a console warning, and the
  partition server then fails the disk closed. So a bug in, or an
  attacker in, the partition server can write inside the partitions it
  serves but cannot rewrite or erase the partition table. A table whose
  headers, arrays or usable range lie outside those zones (legal GPT, but
  not what Toren or common tools write) is served read-only
  (`NONSTANDARD`). A future disk manager gets table writes the same way as
  the installer: a kernel-given mode after the user's confirmation. Known
  limits: the EBRs of MBR logical partitions lie inside the disk and are
  not fenced (MBR disks are served read-only anyway), and the fence does
  not stop writes inside a served partition.
* **What it reads:** the protective MBR in LBA 0, the primary GPT header
  and entry array, and the backup GPT (from the primary's pointer, else the
  disk's last sector). Both header and entry-array CRC32s are checked, and
  each header's fields (its own LBA, usable range on the disk, entry array
  outside the usable range, entry size a power of two from 128 bytes up to
  the sector, at most 1 MiB of entries, at most 128 used entries, used
  entries inside the usable range and not overlapping). A table is
  writable only when the protective MBR and both GPTs are valid and agree;
  anything less (one damaged copy, copies that differ, no protective MBR)
  serves the Toren partition read-only until the user repairs it (the
  installer, later). A backup not at the end alone (an image copied to a
  bigger disk, such as the hardware test stick or the Raspberry Pi's
  card) is judged against the disk size it was made for, and its
  partitions stay writable: those writes stay inside the primary's usable
  range, never in the table. Nothing
  valid at all fails closed: nothing is served to `tfs-server`. A plain
  MBR disk (primary partitions and the logical ones of its first extended
  partition) is listed, and its partitions are readable only through the
  read-only `block-ro` endpoint ([FOREIGN_FS.md](FOREIGN_FS.md)).
* **Toren's type GUID:** `74FEEB0D-DC47-4976-8AAB-AE87B2058072` (Toren
  TFS, a random version 4 GUID chosen 2026-12-16). The served partition is
  the first one of that type; it must start on a 4 KiB boundary, and only
  whole 4 KiB blocks of it are used. Further Toren partitions are listed
  and reported, not served.
* **Listing:** `DESCRIBE` in the block protocol returns the disk (model,
  size, sector size, table kind and state) and its partitions, 32 per
  reply; `tfs-server` passes it on as `DISKS`, and the shell's `lsblk`
  (alias `disks`) prints it through `tfs-client`: number, type name (or
  GUID), name, start LBA, size, and which partition the file service
  uses. Partition names are UTF-16 from the disk: control and invisible
  format characters are shown as `?`.
* **Recognition, not use:** each partition is classified by its GPT type
  GUID and a signature probe (TFS label, FAT boot sector, ext4 and NTFS
  superblocks, others "unknown"). Recognized foreign partitions are shown
  to the user, never mounted for writing and never formatted or resized
  without explicit confirmation in the installer that names the disk
  (model and size) and the partition. This extends the rule above: on
  real hardware Toren changes nothing it did not create unless the user
  confirmed it.
* **Installer:** creates a GPT with an EFI system partition (FAT32, holds
  Limine and the kernel) and a TFS partition (Toren's own type GUID).
  Installing next to an existing OS uses free space only; shrinking a
  foreign partition is out of scope. Plan: [INSTALLER.md](INSTALLER.md).
* **Library:** Toren uses its own parser (option 3 below), because
  `gptman` is still not `no_std` (3.1.1, rechecked on crates.io
  2026-12-16). Cross-checked in the QEMU tests against `sgdisk` (gdisk),
  which writes the test images and verifies the table Toren writes.
  [`gptman`](https://github.com/rust-disk-partition-management/gptman)
  3.1.1, checked 2026-12-16 at upstream commit `795ae39`: licence
  `MIT OR Apache-2.0` (both licence files present), no dependencies apart
  from `nix`, which is optional but in the default features, so Toren
  uses it with `default-features = false`. It reads and writes GPT
  through `std::io::{Read, Write, Seek}` and is not `no_std` yet.
  Upstream has an open issue (#165) and pull request (#167) for `no_std`
  with `alloc` through a sans-IO core, the approach its sibling crate
  `mbrman` (0.7.0) already uses. Plan:
  1. Use `gptman` now in host tools and tests (building test images,
     checking what the installer wrote).
  2. In the partition layer, use the `no_std` version once upstream has
     released it. If it stalls, help upstream with that pull request
     rather than fork; a fork is the fallback.
  3. Acceptable alternative: a small own read-only GPT parser (header,
     entries, CRC32, backup) for the partition layer, with `gptman`
     staying in the host tools and the installer's write path. The parser
     is cross-checked against `gptman` in host tests and fuzzed.
  Chosen: 3. The parser is fuzzed in host tests and cross-checked
  against `sgdisk` in QEMU rather than `gptman` (no new dependency for
  now). `gpt.rs` also has a minimal writer (one Toren partition), used
  only for blank virtio test disks; whether the installer uses it or
  `gptman` is decided with the installer.
  New dependencies follow the dependency policy (licence, `unsafe` count,
  review of the lines Toren uses).
* **Foreign file systems:** read-only first: FAT12/16/32, exFAT,
  ext2/3/4 and NTFS in `user/foreign-fs`, served through the partition server's
  read-only `block-ro` endpoint (any partition except Toren's, in disk
  sectors) to `fsread` and the shell's `foreign` command (done); plan,
  crates and tests in [FOREIGN_FS.md](FOREIGN_FS.md).
  Write support for foreign file systems comes much later and only with
  the same testing as TFS (crash simulation, fuzzing), because a bug there
  destroys data that is not Toren's. Each one is its own user-space
  server behind the partition layer, never kernel code.
* **Open questions:** whether removable
  USB sticks without a partition table (a bare FAT file system) skip the
  partition layer; hot-plug of partitions when USB storage arrives.

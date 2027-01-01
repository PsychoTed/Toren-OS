# ADR-0039: Shared memory model: a protected system reserve, apps share the rest, compressed RAM and encrypted swap

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one). Decided earlier: questions 1-5 decided by John, 2026-12-20; of the migration, zero-fill on first touch for programs that ask for it is approved, by John, 2026-12-22, see step 5, and steps 1 and 2, by John, 2026-12-23
- **Implementation:** Partly built (2026-12-29): steps 1 and 2 of the migration, and zero-fill on first touch (step 5) for programs that ask for it. Steps 6 and 7 (compressed RAM and disk swap) were built 2027-01-01, see there. **Not built:** `mem_reserve`, pressure levels and the low-memory view.
- **Type:** Architecture
- **Replaces:** the interim fixed per-process limits (ABI 0.42: `MAX_PAGES_PER_PROCESS`, `default_page_limit()`, the `mem_map` and `mem_create` size caps) and the "no swap to disk at all" line in [MEMORY.md](../MEMORY.md)
- **Date:** 2026-12-20

## Context

Today every process gets a **fixed page budget**: 64 MiB plus one 4-byte-per-pixel frame of the
screen (`process::default_page_limit()`, ABI 0.42). The compositor gets three frames more, and
`tfs-server` more for Argon2id. One `mem_map` call maps at most 16 MiB, one memory object holds at
most 48 MiB (`MAX_OBJECT_PAGES`). User programs also place their memory at **fixed virtual
addresses**: the app heap at `0x4000_0000`, the GUI pixel arenas at `0x5000_0000`, the compositor's
window store at `0x6000_0000`. That gives the heap a ceiling of 256 MiB before it runs into the next
region. All memory is **committed and zeroed when mapped**; there is no demand paging and no swap.

These limits were right for bring-up: they stop a broken test app from taking the machine down
and keep failures easy to read. They are wrong for a desktop OS:

- A machine with 32 GiB lets an app use 64 MiB. Video editing, image editing, local AI models,
  browsers and games need gigabytes, sometimes most of the machine.
- A per-app number is a guess made by us, not by the user who knows what they run.
- Fixed numbers still do not protect the system: ten apps at 64 MiB each can exhaust a 512 MiB
  machine just as well.

What actually has to be protected is **the user's ability to stay in control**: the kernel, the
compositor, the input path, the secure attention key (ADR-0025), the drivers that the session needs
and the storage service must keep working when apps want more than there is, so the user can see
what is happening and close the app that causes it (John, 2026-12-20).

### How others do it (checked 2026-12-20)

- **Linux** keeps a small amount free through watermarks (`vm.min_free_kbytes`, `watermark_scale_factor`)
  and otherwise lets processes use everything. By default it **overcommits** heuristically
  (`overcommit_memory=0`), so a promise can be broken later and the **OOM killer** picks a victim.
  Desktop distributions add `systemd-oomd`, which kills a whole cgroup when its memory pressure
  (PSI) stays above 60 % for 30 s or swap use is above 90 %. PSI measures the share of time tasks
  stall on memory (`some`/`full`, 10/60/300 s averages, pollable triggers).
- **Windows** uses **strict commit accounting**: the commit limit is RAM plus all page files, and an
  allocation that would exceed it fails at allocation time. Address space can be *reserved* without
  being *committed*. A system-managed page file grows up to 3x RAM or 4 GB (at most 1/8 of the
  volume) when the commit charge reaches 90 % of the limit. Since Windows 10, pages are compressed in
  RAM before they go to the page file (memory compression, `Enable-MMAgent -MemoryCompression`).
- **Fuchsia** (Zircon) watches free memory against watermarks and tells user space one of three
  pressure levels (Normal, Warning, Critical). Under pressure it evicts pager-backed (file) pages
  and discardable memory. At its OOM watermark it shuts down cleanly and **reboots**; it has no
  swap.
- **seL4** does no kernel allocation after boot at all: memory is handed out as untyped
  capabilities, and user-level managers decide who gets what. It shows the far end of
  "policy in user space", at the cost of a resource manager every system must write.
- **zram/zswap** (Linux) keep compressed pages in RAM and can write cold or incompressible pages to a
  backing device. The zram documentation warns that writeback wears flash and offers a write
  budget (`writeback_limit`).

Sources are listed at the end.

## Decision

### 1. Two accounts: the system reserve and the user pool

Physical memory is split at boot into two accounts, both kept by the kernel:

- **System reserve.** Memory that only the kernel and the **trusted set** may charge: the kernel's
  own heap, slabs and page tables, and the processes the kernel starts itself and marks trusted:
  compositor (with its three screen frames), input drivers and the input path, the SAK and lock
  views, `tfs-server`, the boot disk's driver and block service, `session-launcher`, and later the
  swap service (section 6). App processes can never draw from it.
- **User pool.** Everything else. Apps share it, first come first served.

The reserve is **computed at boot**, not hard-coded: the trusted set's measured peak at the screen's
real resolution, plus kernel headroom, plus a safety margin. As a starting point:
`reserve = trusted peak + max(32 MiB, 2 % of RAM)`, capped at 25 % of RAM, and printed at boot and by
`mem`. The numbers are a first guess to be replaced by measurements (open question 4). Kernel
allocations made **on behalf of an app** (its page tables, endpoints, IPC buffers) are charged to that
app in the user pool, as page tables already are (DOS-038), so an app cannot exhaust the reserve
through the kernel.

A trusted process has a budget inside the reserve. If it exceeds it, that is a bug in a trusted
component: it gets `NO_MEMORY` like anyone else; it never spills into the user pool silently.

### 2. No fixed per-app limit by default

- An app may use **up to the whole user pool**. One app can take ~100 % of what remains (video, local
  AI). The per-process counter stays, because the system must be able to say who uses what; its
  limit defaults to "the user pool".
- The **per-call** caps that exist only to bound one syscall's work (`mem_map` 16 MiB, objects 48 MiB)
  go away as limits on the *size* of memory. Long operations (zeroing gigabytes) are done in
  preemptible chunks inside the kernel instead, so one call cannot hold a lock for seconds.
- An **optional per-app limit** can be set by the user on the app's Permissions page (ADR-0037). It is
  the existing `page_limit` mechanism, now set by the user instead of by us. Admins and kiosk setups
  can use it; nobody has to.

### 3. Strict commit, reserve separate from commit

Toren keeps **strict commit accounting** (the Windows model), not overcommit:

- Every page an app *commits* (writable private memory, memory objects it creates) is charged against
  the **commit limit = user pool + disk swap size** (section 6) at the moment it is committed. If the
  charge does not fit, the call returns `NO_MEMORY` right there, where the program can handle it.
- Because no promise is ever broken later, **Toren needs no OOM killer**. Nothing dies at random
  because another process touched a page.
- **Address space** can be reserved without commit (`mem_reserve`, below). A JIT, Wine, emulators or
  a Linux program that reserves terabytes of `PROT_NONE` address space costs nothing until it
  commits. This is what keeps the Linux compatibility layer (ADR-0017) workable under strict commit.
- **Exception (DOS-287):** the Linux library asks the kernel for a mapping of more than 1 MiB only when the program touches it, 256 KiB at a time (until
  2026-12-31: more than 32 MiB, 2 MiB at a time). Up to 32 MiB the program gets nothing if there is not as much free when it asks, so it can still handle that.
  Steam's sign-in window has 1.9 GiB of such memory in 16 processes and touches 0.7: thread stacks and heaps, most of them of a few MiB.
  Browsers make 512 MiB writable in each process and use a few of them, so strict commit stopped Chromium in a machine with
  4 GiB. The kernel's accounting stays strict: no promise that it made is broken, and only the program that touches its own
  memory can end, never another one.
- Compressed RAM (section 5) is **not** counted in the commit limit: it depends on how well data
  compresses, and video frames or AI model weights compress badly. Counting it would be a promise
  we cannot keep.

### 4. Large virtual regions instead of fixed addresses

The user half is 128 TiB on x86-64 (47 bits). Programs stop choosing addresses:

- A new syscall **`mem_reserve(len) -> addr`** reserves a randomized, guard-paged range of address
  space without committing memory. `mem_map` and `mem_map_object` then commit or map inside a
  reservation.
- `libtoren` reserves a large heap region (for example 1 TiB; it costs only address space) and grows
  the heap inside it. The pixel arenas, the compositor's window store and composition frame get
  their own reservations. The fixed addresses `0x4000_0000`, `0x5000_0000` and `0x6000_0000`
  disappear, and with them the 256 MiB heap ceiling.
- Page tables for a reservation are created only when pages in it are committed, and are charged to
  the process.

### 5. Memory pressure: the system handles it, the user is told only at the very end

In normal use the user **never sees a memory message** (John, 2026-12-20: "the system should
throttle itself"). Strict commit is bookkeeping inside the kernel, not something the user meets,
because with swap on the commit limit is far above what a desktop uses. The kernel deals with
pressure on its own, in this order:

1. **Reclaim** what costs nothing: freed heap pages, caches that apps drop when told to.
2. **Compress** cold pages of background apps first, the focused app last.
3. **Swap** pages that stayed cold out to disk.
4. **Throttle** an app that keeps growing faster than the system can reclaim: its own allocations
   wait for reclaim (the way Linux `memory.high` slows a group instead of killing it), so the app
   that causes the pressure is the one that slows down, not the compositor or the other apps.

To drive this, the kernel tracks the user pool against watermarks with levels **Normal, Warning,
Critical** (the Fuchsia levels) plus a **stall measure** like PSI (share of time runnable threads wait
for memory). Warning is only a signal **to apps** (drop caches); it shows the user nothing.

The user is told only when that is no longer enough:

- **Critical** = RAM, compressed pool and swap are nearly full, or the stall measure says the system
  has been thrashing for several seconds. The compositor, which is trusted and runs on the reserve,
  shows a **low-memory view** listing the apps that use most (resident + compressed + swapped), with
  a Close button for each. The same list is reachable through the SAK (ADR-0025) and a task view at
  any time, so the user can always look even when nothing is wrong.
- **Out of commit** (only after Critical): the allocating call fails with `NO_MEMORY`. An app that
  does not handle it ends, and the existing "app stopped unexpectedly" notice (DOS-202) says so.
  Toren **never kills an app on its own** to free memory.

On a machine with swap this should be as rare as it is on Windows and Linux desktops today. On a
machine without disk swap (SD card, USB stick) it comes sooner, and that is the honest price of
protecting the medium.

### 6. Swap: compressed RAM first, then encrypted disk swap

**Tier 1, compressed RAM** (zram-like), on by default on every machine:

- Cold pages of apps are compressed into a compressed pool in RAM, charged to the app that owns them.
  The compressed pool has a size cap (starting point 50 % of the user pool, to be measured). Fast
  compressor (LZ4 class); incompressible pages are left alone.
- This needs **demand paging** first: pages that are not present must fault in from the compressed
  pool (or zero-filled on first touch).

**Tier 2, disk swap**, when the compressed pool is full or pages are very cold:

- Handled by a **trusted user-space `swap-service`** that talks to the block service. The kernel hands
  it pages that are already **compressed and encrypted with an AEAD** under a **per-boot key** that
  lives only in kernel memory: the swap service never sees plaintext and cannot tamper with what it
  gets back (the kernel verifies the tag before it decompresses anything). After a reboot or power
  loss, the old swap is unreadable noise. Cipher per [CRYPTO.md](../CRYPTO.md): AES-256-GCM with AES
  hardware, XChaCha20-Poly1305 without (the kernel already links `chacha20` for its random
  generator).
- Swap lives on its **own GPT partition** made by the installer (decided, John 2026-12-20), not as a
  file in a TFS volume: a copy-on-write filesystem with snapshots must never capture swap, and
  rewriting swap through CoW multiplies disk writes. Being standalone, it can be secured on its own:
  its own partition type GUID, opened only by `swap-service` (no other process gets a capability to
  it), no filesystem on it, trimmed and treated as empty at every boot, and its content is useless
  without the per-boot key anyway. **Fixed size**, set once by the installer and never resized
  (John, 2026-12-20). Default, based on Red Hat's current table (RHEL 9) but a little larger above
  8 GiB because strict commit counts swap in the commit limit:

  | RAM | Swap partition |
  |---|---|
  | under 2 GiB | 2 x RAM |
  | 2 to 16 GiB | = RAM |
  | over 16 GiB | 16 GiB |

  Never more than 1/8 of the disk, and the user can change it in the installer. The old "2 x RAM"
  rule dates from when RAM was small; at 32 GiB it would spend 64 GiB of SSD on swap that a
  desktop practically never fills.
- **Disk wear (TFS cares).** Only pages that stayed cold through the compressed tier are written;
  they are written compressed; writes have a daily budget (like zram's `writeback_limit`); and the
  service reports its writes. Media type comes from the detection already planned for TFS (NVMe,
  ATA IDENTIFY word 217, VPD 0xB1).
- **Default (decided, John 2026-12-20):** on for installs on SSD and HDD, **off on SD cards, eMMC and
  USB sticks** (they wear fast and are slow). The installer shows what it chose and why. Swap use and
  writes show in the task view; the user is only interrupted by section 5's Critical view.
- **Hibernation is not supported**: it would need the swap key to survive a reboot, which needs its
  own design (TPM sealing or the recovery key) and its own ADR.

**Never swapped, never compressed:**

- kernel memory and the whole system reserve (the trusted set);
- key material and other secrets: a **locked** page flag on `mem_map`/`mem_create` (like `mlock`)
  keeps pages in RAM; apps get a small locked quota (a password manager needs a little, not
  gigabytes);
- DMA buffers, device memory (`map_phys`) and the framebuffer.

### 7. Later: file-backed memory

Large read-only data (AI model weights, game assets) is best **mapped from files**: such pages can
be dropped under pressure and read again from TFS, with no swap writes at all. This needs a page
cache contract between the kernel and `tfs-server` (a user pager in Fuchsia terms) and gets its own
ADR. It is named here because it is the right answer for "a local AI model larger than free RAM",
better than swap.

## Migration

Per John's rule, nothing here starts until the current work is verified on hardware: this changes
how all RAM works, and debugging two things at once would be painful. Each step is its own PR, with
tests, and leaves the system working.

1. **Accounting only.** Two accounts (reserve, user pool), trusted flag on kernel-started programs,
   reserve computed and printed at boot, `mem` shows per-process charge. No limits change. Measure the
   trusted set's peak at 1080p and 4K.
   *Done (ABI 0.65).* Measured in QEMU with a file service in RAM and four windows that fill the screen: 93 MiB at
   1920 x 1080 and 138 MiB at 2560 x 1600, so about 46 MiB and six frames of the screen (4K was not measured, QEMU's
   firmware gave no such mode). At 1920 x 1080 the compositor had 46 MiB, the file dialog 21 and the others 26. The
   formula became `reserve = 112 MiB + 3 frames + max(32 MiB, 2 % of RAM)`, at most 25 % of RAM: the compositor's
   whole budget (64 MiB and 3 frames) and 48 MiB for the others. The trusted set is `programs::TRUSTED`.
2. **Drop fixed per-app limits.** Default limit = user pool; trusted processes charge the reserve;
   chunked zeroing replaces per-call caps; `MAX_OBJECT_PAGES` grows to the pool. Test: one app
   allocates until `NO_MEMORY`; compositor, terminal, SAK and closing the app still work; memory
   returns after close.
   *Done (ABI 0.66).* The reserve has a part for the kernel and one for the trusted programs, and other programs get a page
   only if what is left of both stays free. Long calls work in steps of 16 MiB. Different from section 1: the kernel and
   the trusted programs may also use free memory outside the reserve, since `tfs-server` needs up to 1 GiB for Argon2id
   when a password opens the disk, which no reserve can hold. Each trusted program keeps a fixed budget, so a leak still
   gives it `NO_MEMORY`. So a password slot cannot be opened while other programs hold nearly all memory. That is for the
   steps with memory pressure and swap. The test is the QEMU case `memory-full`.
3. **Address space.** `mem_reserve` syscall (ABI bump), libtoren heap in a large reservation, GUI
   arenas and window store move to reservations; fixed addresses removed.
4. **Pressure levels and the low-memory view.** Notifications to apps, Critical view in the
   compositor, list behind the SAK, optional per-app limit on the Permissions page.
5. **Demand paging** (zero-fill on first touch, present/not-present fault path).
   *Approved to be built before steps 1 to 4, and alone (done, ABI 0.53):* `mem_map` with a flag that a program sets itself. It changes
   no limit, and the promise of section 3 holds: the pages are counted when they are asked for, and are there when
   they are touched. The rest of this ADR was still a proposal then.
6. **Compressed RAM** (aging, eviction, locked flag, compressed pool cap).
7. **Disk swap** (`swap-service`, swap area in the installer, per-boot AEAD key, write budget, media
   rules, warnings).
   *Steps 6 and 7 done together (ABI `swap`, [MEMORY.md](../MEMORY.md) "Stowed pages").* Different from section 6:
   - Compressed RAM is on only with a swap partition. Under strict commit it lets no program have a page more by itself: each page that was promised has its
     place in memory already. So step 6 alone would only have cost time.
   - The cipher is ChaCha20-Poly1305 on all machines. The kernel uses no vector registers, so AES in software would be slower. A counter as the nonce is enough, since
     the key lives as long as the counter.
   - Groups of compressed pages go to the disk as whole pages of 4 KiB, so that a small page does not cost a block.
   - No daily budget for writes. With strict commit, a page that was promised must have somewhere to go, so a budget that is used up would stop programs. `mem --json`
     shows what has been written.
   - Not built: the locked flag, choosing the size in the installer, and telling the disk (trim) at the start that the old content is unused.
8. **File-backed mappings** (separate ADR).

## Alternatives considered

- **Keep fixed per-app limits, raise the numbers.** Still a guess, still wrong on both small and
  large machines, and does not protect the system (many apps together still exhaust it). Rejected.
- **Overcommit with an OOM killer (Linux).** Lets programs that reserve too much work without
  changes, but turns "out of memory" into a random death later, which is exactly the "silent death"
  we want to avoid. With `mem_reserve`, the compatibility reason for overcommit mostly goes away.
  Rejected, with an open question on an opt-in ratio.
- **Reboot on OOM (Fuchsia).** Fine for an appliance, unacceptable on a desktop where the user has
  unsaved work in other apps. Rejected.
- **All memory policy in user space (seL4 untyped).** Clean, but it moves the reserve logic into a
  user-level manager that itself has to be trusted and kept alive under pressure. Our kernel already
  allocates; two kernel-held accounts are simpler. Rejected for now.
- **No disk swap at all** (the old MEMORY.md line). Safe for SD cards and data leaks, but a machine
  with 8 GiB running a video editor would then just fail. Per-boot encryption removes the leak
  argument, the media rule removes the SD card argument. Replaced.
- **Swap file inside TFS.** Snapshots would capture swap, CoW would multiply writes. Rejected in
  favour of a dedicated area.
- **Swap service holds the key.** Simpler kernel, but a compromised swap service could read all
  swapped memory of every app. Rejected: the kernel encrypts.

## Consequences and accepted drawbacks

- The kernel grows: demand paging, page aging, a compressor and an AEAD. Size is measured per step
  against the budget in `budget.txt`; per the size rule, the budget never removes a safety check.
- Strict commit means a program that commits far more than it touches fails early on a machine
  without swap. That is visible and fixable; a random kill is not.
- Compressed RAM costs CPU time and helps desktops with many idle apps much more than one huge AI
  model or video project. Those need disk swap or file-backed mappings.
- Disk swap is slow and wears flash; the warnings, the write budget and the media rule limit that,
  they do not remove it.
- Trusted components must stay within their part of the reserve; a leak in the compositor now shows
  up as `NO_MEMORY` in the compositor, not as a slow loss of app memory.

## Open questions for John

Decided (John, 2026-12-20):

1. **Strict commit** stays as kernel bookkeeping; the user-facing path is silent in normal use
   (reclaim, compress, swap, throttle) and the user is told only at true Critical (section 5).
2. **Disk swap default**: on for SSD/HDD, off for SD/eMMC/USB.
3. **Swap area**: its own GPT partition made by the installer, secured on its own (section 6).
4. **Full swap**: the partition does not grow like the Windows page file; when it is full the
   system shows section 5's Critical view. A growable second swap area can be revisited later.

5. **Compressor and AEAD in the kernel** (speed before size budget): the compressor is a widely used,
   well-tested `no_std` LZ4-class implementation with a safe decoder, chosen in step 6; its
   decompress path gets a fuzz target, even though the kernel only ever decompresses data it
   compressed and authenticated itself. Swap size: fixed, per section 6.

Still open:

1. **Reserve size**: measured in step 1, see there. To be checked on hardware with a disk and at 4K.
2. **Hibernation**: leave out (recommended) or plan a sealed swap key later?

## Sources

- Linux `/proc/sys/vm` documentation (min\_free\_kbytes, watermark\_scale\_factor, overcommit\_memory,
  OOM): https://docs.kernel.org/6.9/admin-guide/sysctl/vm.html
- Red Hat Enterprise Linux 9, recommended swap size: https://docs.redhat.com/en/documentation/red_hat_enterprise_linux/9/html/managing_storage_devices/getting-started-with-swap_managing-storage-devices
- Linux PSI: https://docs.kernel.org/accounting/psi.html
- Linux cgroup v2 `memory.high` (throttling instead of killing): https://docs.kernel.org/admin-guide/cgroup-v2.html
- systemd-oomd defaults (oomd.conf): https://man7.org/linux/man-pages/man5/oomd.conf.d.5.html
- zram (writeback, writeback\_limit, recompression): https://docs.kernel.org/_sources/admin-guide/blockdev/zram.rst.txt
- Windows page file and commit limit: https://learn.microsoft.com/windows/client-management/introduction-page-file
- Windows memory compression (MMAgent): https://learn.microsoft.com/en-us/powershell/module/mmagent/enable-mmagent
- Fuchsia memory reclamation and pressure levels: https://fuchsia.dev/fuchsia-src/concepts/memory/memory_reclamation
- seL4 (untyped memory, user-level resource management): https://en.wikipedia.org/wiki/SeL4

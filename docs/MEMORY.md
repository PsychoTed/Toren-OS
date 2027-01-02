# Memory management and interrupts

The first part describes what is actually built (from 0.2 on; each section says when). The second part ("Target state") describes where we are going. The interface for pools shall not be locked down until the target state is thought through.

## Boot

1. Limine loads the kernel at a **randomized address** (KASLR). The kernel is built as relocatable
   (static PIE) and `limine.conf` has `kaslr: yes`. Without both parts there is no KASLR. The
   relocations are packed (`DT_RELR`, `-z pack-relative-relocs`): about 0.5 KiB instead of 35 KiB
   of RELA entries; Limine applies them. The direct map of all memory begins at a
   random address too, in steps of 1 GiB. The kernel makes top-level entries for the RAM and for devices
   below 4 TiB (ARM: 1 TiB), or what the CPU can address (DOS-371).
2. Own GDT and TSS (Limine's reside in memory that shall be reclaimable).
3. **The buddy allocator** is built from Limine's memory map: blocks of 4 KiB to 4 MiB, one byte
   of metadata per page, free lists stored in the free pages themselves. Blocks are handed out as owned
   `PhysicalBlock` and checked when freed (see Physical blocks below).
4. **Own page tables** are built and loaded. The kernel is mapped section by section:
   code = read + execute, constants = read-only, data = read + write, never execute.
   All RAM is mirrored (HHDM) as read + write, never execute, with 2 MiB pages where possible.
   The framebuffer is mapped write-combining (via PAT). Reserved regions (device registers,
   PCI windows) are not mapped in advance, but on demand and uncached (`mm::map_phys`, see below).
   **All mappings here are mandatory (DOS-018):** if one fails (out of memory for a
   page table, a page already mapped to another physical address) boot halts with
   `boot_map_failed`, region, address and error, **before** CR3 is switched. The only allowed overlap
   is two entries in the memory map sharing an edge page, and then only if the page already points to the same
   physical address. Before the switch, every page in the kernel's sections is also checked against the new
   tables: right physical address and exact right permissions. Test case `boot-map-fail` (BIOS and
   UEFI) with fault injection.
5. The kernel switches to an **own stack with guard page** and continues there.
6. Heap, then the console's grid on the heap, ACPI (MADT), APIC, timer at 100 Hz, keyboard and
   serial port via interrupts.
7. **Bootloader memory is reclaimed** (0.3, `mm::reclaim_bootloader`): what the kernel needs from Limine
   (memory map, bootloader name, kernel address) is copied to the heap, and then Limine's
   page tables, memory map and boot stack are handed to the buddy allocator. In QEMU with 512 MiB that is approx. 2.5 MiB
   (BIOS). After that, `limine::Request::response` halts every read of a Limine response with a
   panic, since the memory may have been handed out to something else: such a read is always a bug.
   The order matters: other processor cores started via Limine wait in the bootloader's memory,
   so SMP must start them before reclamation.
8. **ACPI reclaimable memory (DOS-045)** is handed to the buddy allocator once ACPI discovery
   and late platform setup have finished. The kernel retains owned MADT data, FADT and HPET
   register descriptors, table signatures, and the units and reserved ranges of DMAR or IVRS. ACPI NVS remains
   reserved. Self-test kernels overwrite reclaimed ACPI and bootloader frames before reuse
   and check that the copied data survives.

## Device registers and fixed physical regions: `map_phys` (DOS-017)

`mm::map_phys(phys, len, flags)` maps a physical region in HHDM (ACPI tables, LAPIC, I/O APIC)
and returns `Result`:

- **Existing mappings are checked.** A page already mapped is accepted only if it points to the
  same physical page, has **exactly** the requested cache mode, is not executable and has at least the requested
  permissions. An uncached device register thus never receives a cacheable mapping and vice versa
  (`Conflict`). A writable mapping is accepted when only reading was requested, since RAM in HHDM is always
  read + write. The cache mode is decoded from the PAT index; indices the kernel never uses are not accepted.
- **All or nothing.** The entire region is checked before anything is changed. If a mapping then fails,
  the pages that that specific call had mapped are unmapped again (with TLB shootdown), and existing pages are not
  touched. A dedicated lock (`MAP_PHYS`, before page tables in lock order) ensures nothing else modifies
  the window in the meantime.
- Executable and user mode are rejected (`InvalidFlags`), as are empty regions, overflow and
  regions outside the HHDM window (`InvalidRange`).
- Callers handle the error: an ACPI table that cannot be mapped is skipped, LAPIC and I/O APIC
  halt boot with a clear message (without them there is no timer).
- Self-test `map_phys`: new uncached mapping, same again, cacheable against uncached (rejected),
  conflict in the middle of a region (nothing mapped), fault injection at second new page (what that call mapped
  is removed, existing page untouched), RAM against uncached, invalid calls.

## Heap and slab caches (0.3)

- **The heap** (`mm::heap`) has a randomized start in its own part of the address space, a guard page before it,
  grows in steps of 256 KiB and zeroes everything freed. Large allocations (over 1 KiB) use
  `linked_list_allocator`. Growth is all or nothing (DOS-032): if a page fails, those that
  managed to be mapped are unmapped (with TLB shootdown) and returned, so the heap's end and the mapped pages
  always match and the next attempt can succeed when memory suffices again.
- **Allocation failure in syscalls (DOS-033).** A syscall must not halt the kernel because the heap
  is full: everything syscalls allocate is done fallibly (`try_reserve`, `mm::try_box`) and becomes
  `NO_MEMORY`. `vec!`, `Box::new` and similar, which abort on out of memory, are used only where an
  error would be fatal anyway (boot).
- **Slab caches** (`mm::slab`) for allocations up to 1 KiB, in seven size classes (16 to 1024
  bytes). Each slab is a 4 KiB page with a small header first and equal-sized objects after, aligned
  to their size. Allocation and freeing take constant time. Slab pages are borrowed from the heap, so they
  get the heap's randomized placement and guard page. A completely empty slab is returned to the heap, except one
  reserve per class. Objects are zeroed when freed. `mem -v` displays the classes.
- One set of caches for the entire system, protected by the heap's lock. Per-CPU comes with SMP.
- **Known limitation:** the heap never returns pages to the buddy allocator. The self-test
  allocates 2.4 MB in a `Vec`, and the heap stays at approx. 3.3 MiB afterward. The slab caches do not change
  that, since it is a large allocation. The solution is that large allocations (e.g. 64 KiB and more)
  are mapped directly with their own pages and unmapped when freed. That is done when processes and memory pressure
  arrive, not in 0.3.

## Physical blocks: ownership and checking (0.3, DOS-008)

- `frame::alloc_block(order)` returns a `PhysicalBlock` (address + size) that cannot be copied, and
  `free_block` takes it by value. Wrong size or double free cannot be written with it.
- Where a mapping or page table owns the page, the transition is made explicit: `into_raw()` relinquishes
  ownership and `unsafe fn free_raw(phys, order)` takes it back.
- **Check on free:** the metadata byte per page states whether the page is the start of an allocated block
  (and its size), inside an allocated block, free, or not managed at all. `free_raw` requires
  the start of an allocated block with that exact size. Otherwise the kernel halts (`panic::bug`,
  `frame_double_free` or `frame_invalid`) before the free lists are touched. No extra metadata, but
  every page in a block is written when handed out and freed (at most 1024 bytes for a 4 MiB block).
- What the allocator cannot see: that someone else is still using a page that is freed properly.
  Therefore `free_raw` is unsafe.
- Tested by `crash:double_free` and `crash:bad_order` (must halt) and the self-test `frame_ownership`.
- **Promised pages (ADR-0039):** `frame::Promise` counts pages that somebody was told they have but that
  nobody has taken yet. They stay free, but only the holder of the promise can get them (`take`); every other
  allocation, also `alloc_dma32`, fails as if they were gone. Only single pages can be promised, so
  fragmentation cannot break a promise. Dropping it gives back the rest. Used by memory that is mapped on
  demand (below). Self-test `frame_promise`.
- **Banks (DOS-118):** the metadata covers the stretches of memory that there are (`frame::Banks`), and not the holes between
  them. Holes under 64 MiB get bytes too, so that the many small ones of firmware share a bank. There are at most 16 banks; with
  more stretches than that, the two with the smallest hole between them become one. Banks begin and end at whole 4 MiB blocks,
  so a block and its buddy are always in the same one. A page between two banks is unmanaged, and a search through all
  memory skips the holes. Self-test `frame_banks`, with a bank at 1 TiB and with 40 stretches.
- **Accounts (ADR-0039, section 1):** every allocated and every promised page is counted for the kernel, for the
  trusted programs (`programs::TRUSTED`: the compositor, input, the way to the disk) or for the other programs
  (`frame::Account`). The page's metadata byte says which, so it leaves the right account whoever frees it. An
  address space has an account, and its pages, page tables, promises and memory objects are in it. `mem` shows
  them, and `ps` shows all that a program pays for. Self-test `memory_accounts`.
- **The system's reserve (ADR-0039, section 2):** `mm::reserve` is computed at boot: a part for the kernel and one for the
  trusted programs. Another program gets a page only if what is left of both parts stays free, so it can have all the
  rest, and `NO_MEMORY` after that. The kernel and the trusted programs may take any free page. A trusted program has a
  fixed budget too (`process::TRUSTED_PAGES`), so a leak in one shows. What the file service holds for other programs is not in
  the reserve: the pages of files that it lends, and since DOS-351 the parts of files that they map (`mem_create` with 1 as `source`).
  Its page tables for the pages to lend are, 0.3 % of the memory. Self-test `memory_reserve`, and the QEMU case
  `memory-full`, where one program takes everything while the desktop is used.
- **Bootloader memory (DOS-022):** there is no function that adds an arbitrary region
  as free. Before selecting allocator metadata, the kernel checks whole-page ranges against
  the memory map. Any overlapping entry with a different type vetoes that page, including
  partial overlaps. Conflicts are logged and skipped. Same-type overlaps are counted only
  once. Bootloader and ACPI pages are marked separately and each group is released once. The kernel's image, the allocator's metadata and reserved memory are
  `UNMANAGED` and can never end up in the free lists. The function (and `mm::reclaim_bootloader`) is
  `unsafe`: the caller promises that no one is using bootloader memory anymore. Self-test `reclaim`
  (the kernel's code is `Unmanaged`, a second reclamation yields 0, marking holds even with parked
  cores) and compile checks.
- `heap` never returns pages, and the kernel half's page tables are never freed: they retain their
  pages via `into_raw`. `paging::translate` reads the kernel half's tables without a lock and presupposes precisely
  that (DOS-014). The user half's tables are freed, however (0.4), and are therefore accessed only with a lock, see
  Address spaces below.

## Per-process address spaces (0.4)

Each process gets its own **user half** (PML4 entries 0–255, addresses below
`0x0000_8000_0000_0000`). **The kernel half** (entries 256–511) is shared: each new space copies
the kernel's PML4 entries once, and the tables beneath them are shared. On Intel CPUs open to Meltdown a
process has two roots, and ring 3 runs on the one without the kernel (ARCHITECTURE.md, "Page table
isolation"). Both count against its memory quota.

- **Frozen kernel half.** Immediately after the heap starts, all PML4 entries in the kernel half that
  the kernel will ever need (heap, stacks, HHDM for all RAM and the first 4 GiB) are created,
  and thereafter no new ones are created (`freeze_kernel_half`). The copy in each space thus never becomes
  stale. A mapping that would need a new entry is rejected (`KernelSlotMissing`).
  Limitation: device registers above 4 GiB and outside RAM (e.g. 64-bit PCI windows) cannot be
  mapped with `map_phys` until needed, and then as an intentional addition in the freeze.
- **Own tables per space** (`arch::paging::UserTables`), owning their pages, their tables and
  their root, and returning everything when the space disappears. The kernel's `map`, `unmap` and `translate`
  reject or do not respond for the user half.
- **Lock and lifetime (replaces the assumption in DOS-014 for the user half).** The user half's tables
  are accessed only via `mm::addrspace::AddressSpace`, with a per-space lock (`translate`, `map`, `unmap`), and
  are freed only in `Drop` when the last `Arc` has been dropped. No reader can thus follow a pointer to a
  table being freed concurrently.
- **No core has the root loaded when it is freed.** The scheduler switches CR3 when a thread in another
  space takes over, marks the new space active on the core **before** the switch and the old one left
  **after**. `Drop` halts the kernel (`address_space_active`) if any core is still marked.
  Without PCID, the CR3 switch flushes all non-global TLB entries and page table caches, so a core that has
  left the space has nothing left of it. On a CPU that isolates the kernel, with PCID, the switch flushes the kernel's
  PCID, and the program's is flushed on the way out, before any program runs (`isolation::prepare`).
- **`unmap` in a space:** the entry is removed under the lock, then TLB shootdown, and only after that is
  the page returned. Only the cores in the space's `active` mask are asked (`AddressSpace::forget`).
  The entry is written before the mask is read, and a core marks itself before it loads the tables. So a core
  that is not in the mask either has left, and forgot everything then, or finds the new entry.
- **W^X and address limits:** a page is never both writable and executable (`WriteAndExecute`), and only
  addresses in `0x1_0000..0x0000_8000_0000_0000` are accepted (the first 64 KiB, like Linux `mmap_min_addr`,
  are never mapped). User pages are never global.
- **Physical W^X and user code (decision):** an executable user page is writable to *the kernel* via HHDM,
  like all RAM. That does not violate the policy: physical W^X without exception applies to the kernel's own code, and
  the program itself can never write to its code via any alias (JIT is the controlled exception
  with capability). Removing the HHDM alias for user code as well is possible later (as for the kernel's
  image) but requires splitting 2 MiB pages in HHDM.
- **Memory objects (0.5, `mm/memobj.rs`):** pages that several spaces map. The object owns them; a
  space maps them as *borrowed* (software bit 9 in the leaf entry), so neither `unmap_range` nor the
  tables' `Drop` frees them. Instead the space keeps a reference to each object it maps (with a count
  of its pages there) and lets go only after the TLB shootdown that removed its last page, so the
  object's pages are freed after every core has forgotten them. Lock order `tables` → `shared` →
  `mm::frame`. Self-test `mem_objects`; `elftest` shares a buffer between two processes.
- **Revocation of mapped objects (ABI 0.8, decided by John 2026-12-11):** each mapping hangs on a
  hidden capability node (`cap::Table::derive_mapping`), a sibling of the handle used, and the object
  keeps a record of it (space, address, rights, notification; at most 64). When a revocation frees that
  node (`cap::Freed` → `MemObject::node_gone`), `AddressSpace::revoke_object` cuts the mapping before
  `cap_revoke` returns: read-only leaves are swapped in one atomic store to a global zero page
  (`memobj::zero_page`, allocated at boot, never freed; still marked borrowed, so `unmap_range` skips
  it), writable leaves are unmapped; one shootdown per 64 pages. Only leaves that still hold the object's
  page are touched. A mapping made while a revocation runs is checked under the `tables` lock after it
  is mapped (`map_object`'s `alive`): if its node is already gone it is undone, otherwise the
  revocation finds the record and waits for the lock. A mapping can show a part of the object (ABI 0.61). Its
  record keeps one bit for each page that the mapping still has: `unmap_range` clears the bit of each
  unmapped object page in the one record that it belongs to (same space, address and page of the object, and
  the bit is set). The bits are needed because a hole in one mapping can be filled with the same pages through
  another. A record without pages is dropped with its node after the locks are released (`MemObject::reap`,
  DOS-056). So a stale record can never cut a later mapping at the same address. When a space lets go
  of an object it forgets its records (`MemObject::forget`), also in `Drop` (after moving the objects
  out of `shared`). Lock order `tables` → `shared` → an object's records, a leaf lock: the capability
  arena and notifications are never taken under it, and a node is closed only without a space's
  locks. A space can map 1024 objects, and that of a program that Toren needs 4096. `unmap_range` looks for the object of a page among all of them, with interrupts off,
  so a batch ends after four such searches. Self-tests `mem_revoke`, `mem_stale_record`, `mem_parts`, `many_objects`; `elftest` checks it end to end.
- **The screen as a memory object (ABI 0.9, `display.rs`):** `MemObject::device` covers the
  framebuffer's physical pages (not owned, never freed, charged to nobody) with cache mode
  write-combining. User mappings are write-back only (`UserTables::map`); only memory objects map with
  the cache mode the kernel chose for them (`map_borrowed` → `map_cached`). The kernel keeps the root
  capability in its own table and gives a program a child (`Table::derive_into`), so it can revoke the
  screen when the program ends (`display::process_gone` from `Process::leave`). Self-test `display`.
- Self-test `address_space` (frozen kernel half, W^X, address limits, lookup with lock, `unmap`, everything
  returned after `Drop`) and `address_space_smp` (threads in the same space on each core load the space's
  root and see the kernel half, the space is inactive everywhere once they are cleaned up, all memory returned).

## Kernel stacks (0.3)

`mm::stack` hands out kernel stacks (threads, the kernel's main stack, the IST stacks for double fault, NMI and
machine check).

- **Slots with fixed limit:** at most 8,320 stacks simultaneously (8,192 threads, and 8 per core for exceptions and entries), at most 32 pages (128 KiB) per stack. Each
  stack has its own 256 KiB slot in a 2 GiB region with randomized start. The stack sits at the top
  of its slot and the rest of the slot below it is always unmapped, so the guard region below a stack is
  at least 128 KiB.
- **Reuse:** a freed slot is marked free in a bitmap and handed out again, lowest free
  first. Pages are unmapped before the slot is marked free.
- **Errors instead of panic:** `alloc` returns `Result`. Capacity is checked before anything
  is changed (`Full`), wrong size is rejected (`BadSize`), and if a page allocation or mapping fails
  mid-way the mapped pages are rolled back (`OutOfMemory`). State is then the same as before
  the call. `sched::spawn` forwards the error to the caller.
- **Ownership in the type:** `alloc` returns a `KernelStack` that cannot be copied or cloned, and
  `free` takes it by value. Double free and freeing an arbitrary address thus cannot
  be written. Stacks that shall remain (main stack, IST) are made permanent with `leak`.
- **What the type does not know:** which stack a CPU is on. The scheduler hands a thread's stack to
  `free` only once the thread is dead and not the one running (`sched::reap`). With SMP this is supplemented with
  a check that no core is running the thread (step 5).
- Lock order: the stacks' lock is taken before page tables and page allocator, never the reverse.
- The self-test `stacks` fills all slots and tries once more, creates and frees 200 times
  (same slot, all pages returned), simulates a fault on the third page, and checks the size
  limits and guard region.

## Per core (0.3, SMP)

Each extra core costs approx. 66 KiB RAM (measured, `ram_per_cpu_kib`; 0.3: approx. 36 KiB): boot stack 16 KiB
(becomes the core's idle thread), three IST stacks of 16 KiB each (double fault, NMI and machine check, since 0.4
step 2, DOS-025), own GDT and TSS on the heap and an entry in the static per-CPU table. NMI and #MC
get dedicated stacks because they can arrive anywhere, even in the syscall's first and last
instructions when `rsp` is still the user's. The stacks are made permanent (`KernelStack::leak`), since the kernel never shuts down.
A kernel thread costs approx. 16.5 KiB (`ram_per_thread_b`): 16 KiB stack plus the thread's closure. The thread table
(one place for each MiB of memory, 512 to 8,192, at about 40 bytes each with what the searches and the message queues need) is allocated once at boot.
A thread's own data comes with the thread.

## Console memory

Up to 0.3, the console's character grid was a static table for 240x100 characters, 8 bytes per character:
188 KiB in the kernel's image regardless of display. Now the grid is allocated on the heap in the exact size of the display, with
character and color packed into 4 bytes (1280x800 in QEMU: 158x36 characters = 22 KiB). The kernel's image shrank
from 364 to 188 KiB.

## Security in memory

| Protection | Status | Checked by |
|---|---|---|
| Virtual W^X: no mapping both writable and executable | `map()` rejects, and `audit()` walks the kernel-half tables | `selftest`, `security`, `crash wx` |
| Physical W^X: no executable physical page writable via any alias | the kernel's image is mirrored read-only in HHDM, and `audit()` compares all writable mappings against all executable physical pages | `selftest`, `security`, `crash hhdm` |
| Relocated pointer tables read-only (RELRO, DOS-188): `.data.rel.ro`, `.got`, `.dynamic` (ISR/IRQ tables, vtables) | Limine writes them once when it relocates the kernel; `paging::init` then maps that page-aligned range read-only | `selftest` (sections), `crash relro` |
| NX on all data, heap and stack | on | `crash nx` |
| WP: write protection applies to the kernel too | on | `crash wx` |
| SMEP, SMAP, UMIP | on if the CPU has them (`-cpu max` in QEMU). The kernel never touches user memory directly | `security`, `crash smap`, `crash smep` |
| Page table isolation (Meltdown, DOS-247) | on where the CPU needs it: ring 3 runs on page tables with only the kernel's entry code, tables and stacks | `selftest` (page_table_isolation; `selftest-bios-intel` in QEMU), `security` |
| User-mode programs cannot halt the kernel | exceptions in ring 3 terminate the process (`USER_FAULT`), and so does a fault on the `iretq` back to ring 3 (DOS-204); gates in the IDT have DPL 0; no I/O bitmap | `selftest` (user_faults) |
| KASLR for the kernel, randomized start for heap and stacks | on (RDRAND if present, otherwise TSC, which is weak) | `security` |
| Randomized addresses for programs: image, first stack, startup page, and the window with heap, thread stacks and shared buffers (DOS-228) | on, new for every start | `selftest` (aslr) |
| Relocated pointer tables of programs read-only (RELRO, DOS-234) | on, set by the program's start-up code | `selftest` (user_relro) |
| Guard pages below every stack (at least 128 KiB unmapped) and before the heap | on. Stack overflow causes double fault on a dedicated IST stack with clear message | `crash stack` |
| First 4 KiB (and entire lower half) unmapped | on | `crash null` |
| Zeroing: pages when handed out, heap and slab objects when freed | on | `selftest` |
| No reads of bootloader memory after reclamation | `Request::response` panics | `selftest` (reclaim) |

## Three levels of W^X (ADR-0015)

| Level | Definition | Applies |
|---|---|---|
| Virtual W^X | No single mapping is both writable and executable. | Everywhere. |
| Physical W^X | No physical page is executable via one address and writable via another. | The kernel, without exception. |
| Controlled JIT exception | The same physical page has a writable and an executable view, or goes from one to the other. | Only programs with JIT capability in user mode. Today only the second, for Linux programs (ADR-0047). |

**Correction:** v0.2 had only virtual W^X. Kernel code was mapped read + execute, but all RAM, even the kernel's
own image, was mirrored read + write via HHDM. All 14 code pages were thus writable via their
HHDM alias, and `crash hhdm` could write into kernel code without anything stopping it. The bug was found
after an external review. Now the kernel's image is mirrored read-only, and `security` displays both the
virtual and physical audits. Every writable alias of an executable kernel frame is counted
as a violation. The legacy `security --json` field `jit_aliases` is always zero.

## Address randomization for programs (DOS-228)

A memory bug in a program is much harder to use when the attacker does not know where anything is.
Every start of a program gets new random addresses, from the kernel's random generator
(`kernel/src/entropy.rs`). User space is divided so that random placements never collide with each
other or with an address a program picks itself:

| Range | What | Who picks | Possible places |
|---|---|---|---|
| `0x1_0000` – `0x100_0000_0000` (1 TiB) | free: fixed addresses, `ET_EXEC` images (later non-PIE Linux programs) | the file or the program | - |
| `0x100_0000_0000` – `0x4000_0000_0000` | the program's mapping window: heap, thread stacks, shared memory, MMIO and DMA buffers | `libtoren::window` | about 2^34 |
| `0x4000_0000_0000` – `0x7000_0000_0000` | the program image (static PIE) | the loader, `elf::layout` | about 2^33 |
| `0x7000_0000_0000` – 2 MiB below the end | the first stack with its guard page, and the startup page | `process::StackPlace` | about 2^31 (stack) |

- **The program relocates itself** (`libtoren::relocate`), as static PIE does on Linux. The kernel
  would otherwise parse one more untrusted table, and relocations made by the program can only reach
  memory it may write, so code and read-only data need no exception from W^X.
- **Relocated pointer tables become read-only** (DOS-234): before any Rust code runs, `relocate`
  gives the pages of `PT_GNU_RELRO` (`.data.rel.ro`, `.dynamic`, `.got`) to `mem_read_only`, a call
  that only takes write access away, for good: `mem_protect` refuses such a page. `user/check-elf.py` requires that range to have pages of its own.
- **The window, not `mem_map(0)`.** A kernel-chosen address per mapping was considered. Heaps that
  grow in place need a reserved range after them, `pci_dma_alloc_map` already returns the device
  address, and the page tables of a process are freed only when it ends, so mapping and unmapping at
  ever new places would use up its memory quota. One random start per process keeps the layout that
  the compiler checks (`const` asserts), costs no kernel code, and works for all four mapping calls.
- **Limits.** Distances inside the image and inside the window are constant, so one leaked pointer
  reveals the rest of that area, but not the other two. On a CPU without RDRAND/RDSEED the values
  come from timing jitter only.
- **Crash reports** give the instruction pointer as an offset in the image (`USER_FAULT`, the PCI
  driver line, `hwinfo`): the address in the ELF file, so `addr2line -e <program> <rip>` works, and
  the log does not reveal where the process was.

## Memory on demand (`mem_map` with bit 2, ABI 0.53)

A program that asks for it gets each page of a `mem_map` when it first touches it. The rest is as without the
flag. It is the first part of ADR-0039's step 5, and the only one that is approved.

- **The entry.** `AddressSpace::map_on_demand` makes the page tables and writes leaf entries without `P` and without an
  address, with the software bit `UNTOUCHED`. The access is in `READABLE` and `W`, so `mem_protect` and
  `mem_read_only` work on them as on any page. An untouched entry holds no page: `holds_page` says no, since
  freeing what it "points at" would free page 0. For L1TF it is like an empty entry.
- **The promise.** All pages are counted in the quota and promised by the frame allocator (above) at the call. A touch
  takes one of them, so it cannot fail. Unmapping and the end of the process give back the rest.
- **The fault.** Vector 14 has its own stub (`idt.rs`). From ring 3 it asks `AddressSpace::touch`, which puts in a zeroed page
  under the space's lock, or finds that another thread was first. Then the program repeats the instruction, on the same way out
  as after an interrupt (VERW, `swapgs`, a pending end of the process). Any other fault ends the process as before,
  and a fault in ring 0 is still a kernel error.
- **The kernel's own access** (`AddressSpace::copy`): it reads zeroes from an untouched page without spending a page,
  and touches a page that it writes to.
- **No shootdown.** An entry without `P` is in no TLB. A batch of `mem_unmap` in which nothing was touched needs none,
  nor does such a range in `mem_protect`.
- **Several at a time.** A touch right after a page that is there brings 8 pages (`TOUCH_AHEAD`), because the
  program is most likely filling its memory. One page at a time made filling 2 MiB in QEMU a quarter slower than
  without the flag; 8 made it equal, and 16 gained next to nothing more. A touch elsewhere brings one.

Self-tests `on_demand`, `on_demand_smp` (touches against changes and unmapping on several CPUs) and `user_demand` (`elftest`).

## Pages that are filled before anybody sees them (`mem_map` with bit 3, ABI 0.75)

`AddressSpace::map_filled` is `map_new` with one step more ([ADR-0061](adr/0061-files-are-loaded-when-a-program-touches-them.md)). The
Linux runtime uses it to load a part of a file while other threads of the program run.

- **The copy** is made to pages that are not in any table yet, without the space's lock. `copy_from_user` takes the lock for each page
  of the source. If another thread has unmapped it by then, the new pages go back and nothing is mapped.
- **Code** gets its access under the lock, right after the entry is made. The page was never writable in the program. A core that saw the entry
  before that knows it as one that cannot be executed, faults, waits for the lock in `touch` and goes on.
- **At most 1 MiB** (`MAX_FILLED`) in one call.
- Self-tests: `map_filled`, and `user_code` for the capability and what is refused.

## Pages that a program lends to others (`mem_create` with `source`, `mem_map` with bits 4 and 5, ABI 0.83)

`tfs-server` lends the parts of files that Linux programs have read, so that all processes of a command have the same pages
([ADR-0066](adr/0066-linux-programs-share-the-file-pages-that-they-read.md)). The sharing is the one of the next section. Only how an owner is added is new.

- **`AddressSpace::map_to_lend`** is `map_filled` with memory from `Account::Apps`, since only such pages can have several owners. In a
  trusted program they are counted in `to_lend` and not in `pages`: at most `most_to_lend()`, and none while ordinary programs have less than `left_beside()`
  left. When a trusted program unmaps pages, the frame's byte says which count each belongs to (`frame::is_for_apps`).
- **`given_back::wait_for`**: when an ordinary program is refused memory that is only lent, its call asks the lender by a notification and
  tries again when the pages have come back. No lock is held meanwhile, and a trusted program never waits.
- **`AddressSpace::lend`** makes a `MemObject` that is one more owner of each page. The lender's entry gets the bit `SHARED`, so that a later write there makes a copy
  too. The lender's table is locked meanwhile, and all CPUs forget the pages before it is given back, since another thread may have
  closed them for writing just now.
- **`AddressSpace::map_lent`** adds the caller as an owner and maps the pages as its own, without the object. A page with 70 owners is copied.
  Only for ordinary programs: a trusted one would have pages in its budget that are of the other memory.
- Self-tests: `lend`, `lend_limits`, `lend_smp`, and `user_code` for what a program can ask for.

## Pages shared until somebody writes (`process_clone`, ABI 0.58)

`AddressSpace::copy` makes a new space with the caller's own pages, for a Linux program that starts a copy of itself
([ADR-0050](adr/0050-a-copy-of-a-process-shares-its-pages.md)). Besides pages that are lent (above), nothing shares a page this way.

- **Entries.** A shared page has the software bit `SHARED` and never `W`. Whether the program may write is in the software bit
  `WRITABLE`, which `mem_protect` and `mem_read_only` change instead of `W`. A page that nobody has touched stays a promise,
  one for each space.
- **Owners.** The frame allocator's byte for the page has their number, from 2 to 70 (`frame::share`). `free_raw` lowers it, so
  whatever gives a page back does not need to know that it was shared. If a page has 70 already, the next copy of the program
  gets a page of its own at once (`frame::copy_of`), which can be shared by 70 again.
- **Promises.** The byte also says which of two kinds the page is. If an owner may write to it, one page is promised for every
  owner after the first. If none may (code, constants, closed pages), nothing is promised. When an owner of
  such a page gets the right to write (`mem_protect`), `frame::let_write` first promises the copies for all owners and makes
  the page one of the first kind, or `mem_protect` fails with `NO_MEMORY`. Taking the right away again keeps the
  promises, because the other owners may have it. They come back as the owners let go.
- **A write**, by the program or by the kernel for it (`copy_to_user`), goes to `AddressSpace::own`: the last owner gets `W` back,
  any other gets one of the promised pages with a copy, and lets go of the old one after the TLB shootdown. It cannot fail.
- **Pages of memory objects** are not shared this way and not in the copy.
- Self-tests: `copy`, `copy_limits`, `copy_smp`, `copy_read_only`, `copy_read_only_smp` and `user_copy`.

## Stowed pages: compressed memory and the swap partition (ABI `swap`)

On a disk with a swap partition, programs can together be promised the memory of the computer and the room on that partition
([ADR-0039](adr/0039-shared-memory-model-and-swap.md), section 6). `kernel/src/mm/stow.rs` keeps the promise.

**Without a swap partition nothing is stowed.** Strict commit means that every page somebody was promised already has its place in memory.
Compressing some of them would make free memory that nobody could be given.

- **What.** Pages that ordinary programs have for themselves: not code or data shared with a copy of the program, not memory objects, and
  nothing of the kernel or of the programs that Toren itself needs. So nothing on the way to the disk ever waits for the disk.
- **When.** A thread of the kernel (`stow`) works when fewer pages are free than what each part of the system may need at once. First it asks
  `tfs-server` for what it keeps of files ("Pages that a program lends" above). Then it goes round the programs' pages: one
  that was used since the last time stays, and another is compressed.
- **Compressed.** LZ4 (`lz4_flex`, its safe decoder), several pages in one page of memory (a *group*). A page that cannot be made half as large is a group by
  itself, and gains nothing until it is on the disk. The page table entry holds the place instead of an address: not present, with the
  address bits inverted, so that no processor open to L1TF reads anything through it.
- **On the disk.** When the groups take more than a fifth of the memory, or somebody waits for a page, the oldest groups are written, up to 448 KiB at
  a time. Each is encrypted with ChaCha20-Poly1305. The key is made when the disk is attached, and exists only in the
  kernel. After a restart nobody can read the partition, whoever has the disk. Each write has a new nonce (a counter) that the kernel
  remembers with the tag, so a page that was changed, moved or is older than the last write is refused.
- **Who carries it.** `swap-service` has the call `swap` (66) and the partition server's endpoint `block-swap`, which is the swap partition and nothing else. It sees
  only encrypted pages. It is a program that Toren itself needs, and has all its memory before it offers the disk. On a disk without a swap partition it waits
  until the app Disks has made one (docs/INSTALLER.md, "Disks in the running system"). Of a large partition it uses four times the memory: each page there has a record of 56 bytes
  that stays in memory.
- **Back.** The program touches the page, or the kernel does for it: the kernel reads the group if it is on the disk, and gives the
  program its page back with the access it had.
- **A promise is kept.** `mm/frame.rs` counts what can be stowed and what cannot, and promises no more than that there is always a page to be had: who needs one waits
  until the thread has made it free. It waits before it takes a lock.
- **The disk fails, or gives back something else.** Then nobody is promised more than there is from then on. A program that needs a page that was on the disk ends, as if it
  had used an address that it does not have. Such a program may sleep for hours, and keep what others were promised. So if there is less memory than what
  was promised, the program that had most on the disk ends at once, or the largest if none had anything there, and so on until there is enough. The
  others and the system go on.
- **`process_clone`** brings the program's pages back first, since both will have them.

`mem` shows how much room there is, how much is used and how much programs have there. With a disk to swap to, memory that programs have asked for and not
touched yet is among what they have, and free all the same: `mem` says beside "Used" how much "more is promised". The QEMU cases `swap`, `swap-nvme` and `swap-fails` run programs
that need 600 MiB in a computer with 512, and look on the disk for what the programs had in memory.

## Changing access (`mem_protect`, ABI 0.48)

A program can take access to its own pages away and give it back: guard pages, memory that is reserved
before it is used, tables that are read-only between changes. With a `new-code` capability a Linux program can also
turn them into code (see below). The rules:

- **Only pages from `mem_map` can change.** They carry a software bit in the page table entry
  (`CHANGEABLE`), which nothing else sets and `mem_read_only` clears. A page that nobody thought of is
  therefore refused.
- **Empty pages are never executable from the start.** `mem_map` refuses execute, also with the capability, unless it fills
  the pages itself (below).
- **No access is an entry that is not present** but keeps the page. A present entry without `U` would
  also stop the program, but SMAP stops the kernel only at pages with `U`. Such an entry holds the address of
  a page that still belongs to the process, so L1TF reveals nothing of others.
- **Every core uses the new access when the call returns**, also when it only added some: a write through an old
  read-only translation could fault. The shootdown goes 64 pages at a time.

## W^X and compatibility (JIT, emulators, Wine)

The kernel's executable mappings are established at boot. Runtime kernel
mappings are non-executable. The self-test installs an executable alias of a
writable frame to verify that the physical audit fails during the mapping and
passes after it is removed. The test never executes from the alias.

ADR-0015 reserves dynamic code generation for user processes with an explicit
JIT capability. Linux programs have one since ABI 0.56 ([ADR-0047](adr/0047-code-made-while-a-program-runs.md)):
`mem_protect` makes their own pages from `mem_map` readable and executable, or takes that back. A native
program gets `NOT_SUPPORTED`, and all its code still comes from its file.

`AddressSpace::protect_code` does it for 64 pages at a time, with the space's lock held: every page loses all access, every
core forgets it (one shootdown), and then it gets the new access. So no core can still write to a page through an
old translation when another runs it, nor the other way around. A thread that touches such a page meanwhile faults, waits for
the lock in `touch`, and repeats the instruction.

## Memory pools

`pools` displays system memory and the framebuffer with properties (cpu-visible, device-local,
contiguous, write-combining). Only the system pool has an allocator yet. Graphics drivers add
VRAM pools later, and programs will ask for properties, not for hardware.

## Not built yet (intentionally)

- **Memory encryption (AMD SME/SEV, Intel TME):** `security` displays whether the CPU supports it. SME requires that
  firmware has enabled it and a C-bit in each page table entry. TME is enabled in firmware and is then
  invisible to the OS.
- **Of the shared memory model** ([ADR-0039](adr/0039-shared-memory-model-and-swap.md)): `mem_reserve`, telling programs and the
  user that memory is short, and pages that a program keeps out of the swap partition.
- **Per-CPU slab caches** (multiple cores exist since 0.3, see "Per core").
- **Pointer authentication and memory tagging** (ARM PAC/MTE) do not exist in Pi 5's Cortex-A76.

## Interrupts

- The old 8259 PIC is remapped away and disabled. Local APIC and I/O APIC take over.
- The timer is calibrated against PIT and ticks 100 times per second (`uptime`, `sleep`).
- Keyboard and serial port generate interrupts. The interrupt handler only puts bytes into a lock-free
  ring buffer, it never writes to the screen and never allocates memory.
- When the shell waits for a key, the processor sleeps (`hlt`). In v0.1 it spun at 100%.
  Measured in QEMU: roughly 1% of one core when the system is idle.

---

# Target state

## What the hardware looks like

| Hardware | Memory model |
|---|---|
| Desktop PC with graphics card | RAM + separate VRAM over PCIe. CPU reaches VRAM via a window (BAR), copying with DMA |
| Integrated graphics (Intel, AMD APU) | Shared system memory |
| Raspberry Pi 5 | Shared LPDDR4X between CPU and VideoCore VII. Linux reserves a contiguous region (CMA) for display and camera |
| Apple Silicon | Unified memory |
| Multi-processor systems | NUMA: memory closer to certain cores |
| Future accelerators (NPU, etc.) | Potentially multiple specialized pools |

## Memory pools with properties

Programs and drivers ask for **properties**, never for hardware type. Same idea as Vulkan's
memory heaps/types. In v0.2 `Pool` has the fields `kind`, `base`, `size`, `flags`. The target state is broader, and
**the interface shall be able to describe everything below even if only part is used initially**:

| Property | Example |
|---|---|
| Size, free | |
| Visibility per device | CPU, GPU, NPU, a specific PCIe device: which can read/write the region, and via which path |
| Device-local | VRAM is local to the GPU |
| Contiguous | Required by devices without IOMMU (e.g. parts of Pi 5's display) |
| Coherent | Does the cache need to be flushed manually or not |
| Cacheable / write-combining | Framebuffers are write-combining |
| DMA addressability | Which address range a device can reach (some devices only 32 bits) |
| Access cost | Relative latency from a specific CPU/device (NUMA distance, PCIe) |
| Bandwidth | Approximate, for choosing the right pool for large buffers |
| NUMA node | |

The request becomes e.g. "CPU-writable, GPU-readable, preferably device-local, under 4 GiB for DMA". The allocator
chooses pool. Open question: how is "preferably" (requirement vs. preference) expressed in the ABI.

## Efficiency

- **Allocators:** buddy for pages and slab caches for small objects (exists), per CPU with SMP.
- **Zero-copy:** shared memory between processes is a capability. Framebuffer, file cache and
  network packets are passed along without copying. That is what makes IPC in a microkernel fast enough
  (see [IPC.md](IPC.md)).
- **Large pages** (2 MiB, exists for HHDM) for the kernel and large buffers.
- **No `fork()` in native API**, `spawn()` instead. `fork` forces overcommit and OOM killer.
  The Linux layer emulates `fork` (see [COMPATIBILITY.md](COMPATIBILITY.md)).
- **Strict memory accounting by default** via memory budget capabilities: a program granted memory has
  received it for real. Trade-off: slightly more reserved than used. Exceptions may be needed for the Linux layer.
- **Compressed memory first, then encrypted swap to disk** (John, 2026-12-20; this replaced "instead of
  swap to disk"): "Stowed pages" above.
- **Memory pressure signal** so that programs can release caches before anything must be stopped.

## Security (target state beyond what exists)

- Guard pages around user-mode thread stacks as a rule of the kernel, not of each program.
- CET shadow stack on x86 where available. ARM: PAN/PXN. Cortex-A76 (Pi 5) lacks PAC, BTI and MTE.
- `unsafe` only in listed and audited modules (K5 in SECURITY_MODEL.md). Rust eliminates the largest
  bug class (roughly 70% of serious security bugs in Chromium are memory errors [1]) but is not a
  proof.

## DMA buffers: ownership and lifecycle (ahead of user-mode drivers)

The x86 xHCI driver grant supports assignment-scoped allocation of direct DMA
backing through ABI 0.16. The buffer is zeroed, charged to the process and
mapped writable and non-executable. Its device address is published after
pinning. The xHCI assignment budget is 2 MiB, including staged allocations.
The frame allocator keeps separate free lists below and above 4 GiB so a
DMA32 request examines only the low-memory list heads. General allocations
search all suitable high-memory orders before using a low-memory block.
Write-back mappings
require coherent DMA. PCIe No Snoop must be disabled or overridden by
platform enforcement before bus mastering is enabled. The xHCI activation
syscall verifies No Snoop before setting the bus master bit.

**With an IOMMU** ([ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)) a device reaches nothing until its
driver turns bus mastering on, and then only the buffers that the driver was given. The driver gets addresses from a window
below 4 GiB, not physical ones, so all buffers must be there before bus mastering. Memory that the firmware reserves for a
device stays reachable for it, except for USB controllers, which the kernel takes over. When the driver ends, the
device is detached and the unit must confirm it. Then the pages are free, also if the device could not be reset. If it
does not confirm, they are kept as orphaned. The tables take 32 KiB for one disk driver; 16 KiB of them for the unit itself
(`ram_iommu_kib` in `tests/budget.txt`). With AMD's the same takes 44 KiB: 8 KiB for each bus up to the highest in use,
rounded up to a power of two, 12 for the unit, 1 for each number that sends interrupts, and the disk's own. QEMU: `-device intel-iommu` or `amd-iommu`.

The xHCI retirement path
already removes userspace MMIO, verifies controller halt, and disables
bus mastering before releasing an assignment (see ROADMAP). For PCIe
xHCI functions it also checks Transactions Pending. If transactions are
pending, a kernel worker rechecks after waits of 100, 200 and 400 ms. The
assignment remains busy until retirement finishes. That
check is one part of DMA retirement and does not replace completion
requirements for IOMMU invalidation or device translation caches. Revocation of
DMA capabilities is stated in [CAPABILITIES.md](CAPABILITIES.md). This section describes the buffer itself.

**Ownership:** a DMA buffer is a memory object with exactly one owning capability. The owner is the driver
that received it. The buffer is mapped only into that driver's IOMMU domain, never into another device's domain
without an explicit capability. The kernel's own memory and pages with keys are never mapped into any
device domain.

**Lifecycle:**

| Step | What applies |
|---|---|
| 1. Allocation | Whole pages from a pool with the right DMA addressability. Zeroed (K3) |
| 2. Mapping | Into the driver's IOMMU domain, only the buffer's own pages, with least privilege (read-only or write-only if sufficient) |
| 3. Use | The device reads or writes via its I/O address. The driver and possibly a program share the buffer via capabilities |
| 4. Quiesce and unmap | Stop submissions, stop the device, disable bus mastering, and establish DMA completion. For PCIe, wait for Transactions Pending to clear and perform FLR if supported. Then remove the IOMMU mapping, flush the IOTLB and any device translation caches, and wait for confirmation. |
| 5. Zeroing | The buffer is zeroed if it may have contained plaintext |
| 6. Return | Only now may the pages be reused or handed out to anyone else |

**Rules:**

- **No reuse before confirmed unmapping.** Delayed flushing of IOTLB (like Linux's "lazy" mode)
  is not allowed for pages changing owner, since the device in the meantime can access memory that already has a
  new owner. Thunderclap (NDSS 2019) showed that precisely such gaps and shared pages sufficed to read
  data despite IOMMU [2].
- **No shared pages:** a buffer occupies whole pages. A device granted access to a page sees everything
  on it, so other data must not reside on the same page.
- **Crashed driver:** the device may still have I/O in flight. The kernel disables the device's
  bus master function as part of stopping the device. At assignment retirement,
  the kernel releases unpublished buffers and transfers potentially exposed
  pages to the system's `orphaned DMA` account. The x86 `ps` command reports
  the page count, and `security` reports the PCI function, page count and
  reason. The transfer requires no additional allocation.
  Keep each allocation owned by the kernel until completion is verified.
  A missing PCIe capability is not evidence that DMA has drained. If
  completion cannot be verified, the associated pages are never returned
  to the allocator automatically.
  Exposure disables automatic release before the first device address is
  published. The CPU mapping retains a backing reference through its last
  TLB shootdown, including when reset authorizes freeing the backing. Treat allocation while bus mastering is active
  or its state is unknown as exposed at allocation time. Dropping accounting
  metadata cannot release exposed pages.
  Without an IOMMU, stopping the function and draining outstanding
  transactions are insufficient on their own. Reset the device so it cannot
  resume with stale DMA addresses. For xHCI, a verified controller reset
  (HCRST completes, CNR clears and the controller stays halted with bus
  mastering off) is a valid device-specific alternative to FLR. The reset
  and reclamation path runs on the retirement worker for xHCI functions
  with verified PCIe drain status. Behind an IOMMU that is on, the unit must also
  confirm that the device is detached; that alone is enough to free the pages.
  A function that does not stop, drain or reset the way of its own kind is reset as a whole if it has
  FLR. Its pages are then free and it can be assigned again.
  Lack of FLR alone does not quarantine a function. The first retirement
  that retains exposed pages quarantines the function before another driver
  can obtain an assignment, so automatic restarts cannot accumulate
  retained pages.
- **Plaintext:** buffers that contained decrypted data (e.g. file contents or framebuffers)
  are zeroed before being reused or exposed. This also applies when an encryption domain is locked (CRYPTO.md).
- **Without IOMMU** (or with limited IOMMU, as on Pi 5) none of these guarantees apply against the device
  itself. This shall be visible in `security`.

## Sources

1. Chromium, Memory safety, https://www.chromium.org/Home/chromium-security/memory-safety/
2. Markettos et al., "Thunderclap: Exploring Vulnerabilities in Operating System IOMMU Protection via DMA
   from Untrustworthy Peripherals", NDSS 2019, https://www.ndss-symposium.org/ndss-paper/thunderclap/

## User pointers in syscalls (0.4 step 3, decision)

The kernel reads and writes the program's memory only through `AddressSpace::copy_from_user` and
`copy_to_user`: the range is checked (within `USER_MIN..USER_END`, no overflow, at most
64 KiB), each page is looked up **under the space's lock** and must be a user page (and writable on
write), and then copied via HHDM while the lock is held. If a page is missing nothing is copied.

Therefore `stac`/`clac` is **not** used (as planned in the roadmap): SMAP is on at all times and the kernel
never touches a user address directly, so there is no window where a bad pointer can be read,
and no page fault in the kernel to catch. The lock prevents another thread in the process from unmapping
(and freeing) a page mid-copy. The cost is one page table lookup per page, and that
`mem_map`/`mem_unmap` in the same process waits during the copy; both are small for the short buffers
syscalls have in 0.4. The same lock makes `mem_map` atomic (DOS-031, `AddressSpace::map_new`):
the pages are allocated and zeroed before the lock, and then the quota check, all mappings and any
rollback are done under **one** hold of the lock. More than 16 MiB are mapped in steps of 16 MiB, each with its own
hold, so that the others in the process and on the CPU get their turn (self-test `memory_steps`); all pages are promised before the first step, and a
step that fails takes back the ones before it. Two concurrent calls can therefore not both pass
the quota, and rollback removes only the pages that the call itself mapped. The counter `pages` is incremented
under the lock and decremented only after shootdown on unmapping, so it is never lower than the true
value while the lock is held (the quota can be too strict for a moment, never too generous). Pages on demand are handled in the same place (above). If large copies, swap or CoW are needed later,
it becomes `stac`/`clac` with fault handling, as a deliberate decision.

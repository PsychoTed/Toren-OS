# ADR-0023: Capabilities and IPC in 0.5: the implementation choices

* **Status:** Proposal (written while John was away, 2026-12-10; each choice below is the safer of the
  options and is meant to be reviewed before or after step 1 merges)
* **Type:** Implementation
* **Date:** 2026-12-10

## Context

[CAPABILITIES.md](../CAPABILITIES.md) and [IPC.md](../IPC.md) give the design and leave open
questions; CAPABILITIES.md also lists five requirements that must hold *before* the capability
system is implemented (per-process budget, creator pays, depth limit, preemptible revocation, a
test). 0.5 builds both. This ADR settles what the code needs settled, so that the PRs can be small
and each one reviewable against a fixed target.

## Decision

**Handles.** A handle is a `u32`: bits 0–15 index into the process's table, bits 16–31 a generation
that is bumped every time the slot is freed. A stale handle (closed, revoked, reused slot) gives
`INVALID_HANDLE` or `CAP_REVOKED`, never another object (no ABA). Handle 0 is never valid, so
zeroed memory is never a capability. Compatible with ABI.md ("`u32`, index into the table").

**Table and budget.** Each process has a table of at most 256 entries in 0.5 (a const, raised by a
later ADR if needed). Every entry, and every node of the derivation tree, is charged to a
per-process capability budget; an empty budget gives `NO_MEMORY` and never touches the kernel's
shared memory beyond what the budget covers. **Creator pays:** a derived capability is charged to
the process that derived it, also after it has been transferred. The nodes live in one kernel
arena of fixed-size chunks (64 nodes each). A chunk is allocated outside every lock when no node is
free, up to a fixed maximum (128 chunks), and given back when it is empty, so the arena only holds
memory while capabilities exist and the worst case is still known at build time. A node's generation
only grows; a chunk slot remembers one past the highest generation it handed out, so a stale handle
never matches a node in a later chunk.

**Rights.** A `u32` bitmask, the same bits for every object type, unused bits must be zero
(`INVALID_ARGUMENT` otherwise): read 0, write 1, execute 2, map 3, grant 4 (may be transferred in
IPC), revoke 5 (may revoke descendants), send 6, receive 7. Derivation can only clear bits (I2, I3).

**Flags.** `transferable` (I4) and `once` (consumed by its first successful use). `once` is
included in 0.5: it is one bit and one check, and powerbox-style one-shot grants need it.

**Derivation tree.** Parent, first child and next sibling as arena indices (like seL4's CDT, without
its slot layout). Depth limit 64. A transfer in IPC is a move (the sender's entry goes away) unless
the sender derives first; a copy would make two holders of one node, which complicates revocation
for no gain.

**Revocation.** Iterative, never recursive (the kernel stack is small). The node being revoked is
marked first, so nothing can be derived from it or below it while the walk runs; then descendants
are invalidated in batches of 64, with the lock released and taken again between batches so other
CPUs and interrupts are not held off. The call returns only when every descendant is invalid (I5).
A capability in an undelivered IPC message is a node like any other and arrives as `CAP_REVOKED`.

**IPC.** Synchronous endpoints first (call / receive / reply). Messages are at most 4 KiB plus at
most 4 capabilities, copied by the kernel under the address spaces' locks like `debug_write` today.
**No kernel buffering:** a sender blocks until a receiver takes the message (its own buffer is the
queue), so a fast sender can only block itself. Timeouts are absolute deadlines in nanoseconds of
`clock_get`; 0 means "don't wait" (`WOULD_BLOCK`), `u64::MAX` means "forever". If the receiver's
process dies, pending callers get `PEER_DEAD`; if the caller dies, the reply and the capabilities
in it are dropped and released. The direct-switch fast path and the register-only message size are
decided by measurement afterwards, not now.

**Notifications** come after endpoints: one 64-bit word per notification object, signal ORs bits,
wait returns and clears them. No data.

**Naming.** No global namespace. A process gets its capabilities from whoever starts it (the startup
block in ABI.md). In 0.5 the kernel's `run` is that parent and gives each built-in program only the
capabilities listed for it.

**IDL.** Not decided in 0.5. The 16-byte header in IPC.md is used as is; protocols are written as
plain tables in the docs until a service needs more.

**Locking.** Per-process table lock, one arena lock for the tree; order: address space → table →
arena (documented next to the existing lock order in ARCHITECTURE.md). No allocation under any of
them: chunks are allocated before the locks are taken, and freed objects, refunds and empty chunks
are dropped after they are released.

**Order of work (small PRs):** 1 tables, handles, rights, derivation, revocation, budget and the
syscalls `cap_derive`, `cap_revoke`, `cap_close`, `cap_info`, with the resource-abuse test;
2 endpoints and `ipc_call`/`ipc_recv`/`ipc_reply` with capability transfer; 3 notifications;
4 `cap list` (and `--json`) in the shell; 5 measurements (call + reply time) in the test output.

## Alternatives considered

* **64-bit handles with a random tag** instead of a generation: harder to guess, but a handle is
  only meaningful in its own table, so guessing gives nothing the generation does not already stop.
* **Heap-allocated tree nodes:** simpler, but every derivation would allocate in the kernel and the
  worst case would depend on the heap, which is exactly what requirement 1 forbids.
* **Copy on transfer:** see the derivation tree above.
* **Kernel-buffered asynchronous messages:** convenient, but the kernel would hold memory on behalf
  of a sender; shared queues in user memory (IPC.md) cover bulk data instead.
* **Recursive revocation:** shortest code, but unbounded kernel stack use.

## Consequences and accepted drawbacks

* 256 capabilities per process is small for a future desktop application; raising it is a
  const and an arena size, decided when a real service needs it.
* The arena grows with use instead of costing memory up front; its maximum (128 chunks of 64
  nodes) bounds the kernel memory all processes together can pin through capabilities. Allocating
  a chunk can fail, which gives `NO_MEMORY` like an empty budget.
* Changed with ABI 0.71, for large Linux programs: a mapping's node counts in a budget of its own, 1024 for each process,
  and the arena has at most 256 chunks. Ordinary programs cannot take the last quarter of the nodes, so Toren's own services
  can go on whatever the programs do.
* Changed with ABI 0.77, for the service that Linux programs share (DOS-275): a table has up to 1024 entries, and the budget
  is 1023. A table starts with 256 entries and doubles when a new capability finds none free. The longer one is allocated outside
  the lock and then swapped in; without memory for it the answer is `NO_MEMORY` and the old one stays. Entries keep their
  index, so handles do not change. The limit is the same for every process: the service is started by an ordinary shell, and a
  larger limit for some would need a right of its own to give away. It does not let programs take more from Toren's own
  services, which still have the last quarter of the nodes to themselves. But six programs that use everything they may (1023
  capabilities and 1024 mappings) now fill the part for ordinary programs, where ten did before.
* Changed with ABI `memory-for-windows` ([ADR-0074](0074-the-memory-decides-how-many-windows.md)): 4095 capabilities for an ordinary program, and
  65535, which is all that a handle can name, for one of Toren's own. The arena has at most 1024 chunks, so 65536 nodes, and still keeps the last
  quarter for Toren's own services. Nine ordinary programs that use everything they may do not fill the rest.
* Revocation of a large tree is slower than a recursive walk because of the batches; it stays
  bounded and never blocks other CPUs for long.
* Until the shell and services move out (later in 0.5), the kernel's `run` acts as the parent that
  hands out capabilities.

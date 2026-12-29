# ADR-0030: User-space process creation with explicit grants and a process handle

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Supplements:** [ADR-0023](0023-capabilities-and-ipc-implementation.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0029](0029-app-facing-rust-api.md)
- **Date:** 2026-12-17

## Context

Only the kernel can start a program today: the kernel shell's `run`, `pair`, `driver`, `display`
and `session`, and the temporary session launcher (an index into a kernel-owned list). ADR-0023
says the kernel's `run` acts as the parent until "the shell and services move out". Two things
now need a user-space parent:

* **The shell leaves the kernel** (docs/reports/kernel-size-2026-12.md, item C1, about 70 to 80
  KiB). A user-space shell must start programs, and must not do so through a kernel-side policy
  table that grows with every command.
* **ADR-0029 gap 3.** `std::process::Command`, a supervisor that starts apps from their ADR-0027
  manifest, and a terminal that runs programs all need "start this image with exactly these
  capabilities, then wait for it or stop it".

Forces: no ambient authority (ADR-0004, ADR-0027); a child never gets more than the parent
already holds (ADR-0017 requirement 10); the kernel stays small and does no policy it can leave to
user space; nothing a caller controls may reach the kernel's ELF checks after they ran (no
time-of-check/time-of-use); memory and process counts are bounded.

## Decision

### 1. A `spawner` capability is the authority to create processes

A new capability kind `spawner` (kind 8). `process_spawn` needs `SEND` on one. No syscall creates
one: the kernel gives it at boot to the process that starts programs (first the user-space shell,
later the supervisor), **not transferable**. So an ordinary program cannot start programs unless
its parent is changed to give it a spawner, which ADR-0027 leaves to the supervisor.

A spawner object carries a **live-children budget** (16 at first). Each successful spawn takes one
unit; the unit returns when the child has fully ended (all threads gone, teardown done). Spawning
with the budget used gives `WOULD_BLOCK`. Derived spawner capabilities share the object's budget.
This bounds what one spawner can hold: 16 children times the existing per-process limit (64 MiB,
16 threads), in addition to the parent's own.

### 2. The image comes from a memory object, copied, never shared

`process_spawn` takes a `Memory` capability with `READ` (a `mem_create` object filled by the
caller, or a read-only boot-module object the kernel granted, see 0.5 boot-module grants) and the
image length in bytes. The kernel:

1. copies the ELF header and program headers into a private kernel buffer and runs the
   existing `elf.rs` checks (static `ET_EXEC`, at most 16 `PT_LOAD`, W^X, no `PT_INTERP`,
   `PT_DYNAMIC` or `PT_TLS`, size limits) **on that copy only**;
2. allocates the child's pages and copies each segment's bytes from the object, using offsets
   and sizes from the checked copy.

The caller can still write the object during step 2, but that only changes the bytes of the
child it is creating, which it could have chosen anyway; no header the kernel checked is read a
second time. The child never maps the caller's object, so later writes do not reach it.
The same ELF error codes as boot-module programs apply (`bad_magic`, `write_execute`, ...,
docs/ABI.md "Process startup").

Signed images (CRYPTO.md manifests) are **not** checked here yet. When they are, the check
belongs in the user-space supervisor or in this call; that is an open question (below), and the
call's arguments leave room (a flags word).

### 3. Grants are explicit, derived and revocable

The request lists at most 16 grants: name (`[u8; 24]`, the startup-block name), handle in the
caller's table, rights mask and flags. For each, the kernel requires that the caller's capability
is `TRANSFERABLE` and not single-use (`ONCE`; pass such a capability over IPC after the start),
and that the rights mask is a subset of its rights. As with `cap_derive`, `TRANSFERABLE` may be
kept or dropped and `ONCE` added. The child gets a capability
**derived under the caller's**, so the caller (and anyone above it) can revoke what it gave.
Nothing else is inherited: no environment, no working directory, no standard streams. A grant
that fails any rule fails the whole call with `CAP_DENIED` or `INVALID_ARGUMENT` and no process
is created. The startup block (TSB1) is unchanged: grants appear in it under their names, and the
arguments (UTF-8) follow as today.

### 4. The parent gets a process handle

On success the caller gets a new `process` capability (kind 9) for the child, with `READ`
(status), `WRITE` (kill) and `GRANT` (may be passed on if `TRANSFERABLE`). One syscall,
`process_ctl(handle, op, a, b)`, works on it:

* `status`: needs `READ`; running, or the exit status (`Exited(code)`, `Killed`,
  `Fault(vector)`). Fault addresses stay in the kernel log (DOS-186) for now;
* `kill`: needs `WRITE`; ends the child through the normal teardown path, like a fault;
* `bind(notify, bits)`: raise `bits` in a notification when the child has fully ended, so a
  parent waits with `notify_wait` (and later the ADR-0029 wait set) instead of a blocking
  process-wait syscall.

A spawn flag `KILL_ON_CLOSE` ends the child when the last capability to its process handle
closes (a shell's foreground job dies with the shell). Without it a child outlives its parent,
like a started service.

Every spawned process is named `spawned` in process lists. The caller does not choose the name:
some kernel code still recognizes programs by name (the session launcher's terminal), and a caller
must not be able to pose as one.

Since ABI 0.74 it can also have a *label*, so that people can tell such programs apart (DOS-273). The
parent sets it, or a Linux program itself (it can become another one with `execve`). Nobody vouches
for it, so the kernel only stores it and hands it out, `ps` shows it after `spawned:`, and the
Performance app gives such programs another type than Toren's own. Printable ASCII only: nothing
invisible, and no letters that look like others.

A process handle is the only way to see or act on another process. It shows nothing about the
child's own capabilities or memory. This is the ADR-0027 requirement 6 rule: a program sees
itself and its own children. A system-wide list (`ps` for an administrator) needs a separate
read-only capability, decided with the shell move.

### 5. Syscalls (ABI 0.26)

* `37 process_spawn(spawner, request_ptr, request_len)` → process handle. The request is one
  little-endian struct: image handle, image length, flags, personality (0 = native; anything
  else `NOT_SUPPORTED` until the Linux personality exists), arguments pointer and length, grant
  table pointer and count. Copied in once, bounded: at most 16 grants, and arguments no longer than
  what fits in the one-page startup block (4,096 − 32 − 32 × grants bytes).
* `38 process_ctl(handle, op, a, b)` as in point 4.

Every size and count from the caller is checked with `checked_*` arithmetic before use (DOS-070).
Out of memory anywhere gives `NO_MEMORY` and leaves nothing behind (no half-made process, no
budget unit taken).

### 6. What stays in the kernel

The kernel-owned starts that hold hardware or trusted authority stay kernel-side until the
supervisor exists: drivers (`pci-device` grants), the display and session launcher, `power`.
They move only when their own capabilities can be handed to a user-space supervisor, which is
later work. `run` and `pair` become user-space shell commands on top of `process_spawn` (`pair`
creates the endpoint with `endpoint_create` and grants each side).

## Alternatives considered

* **Kernel launcher endpoint with a fixed program table** (like the session launcher). Small, but
  every new command grows a kernel policy table, and `std::process::Command` and the supervisor
  would still need real spawn later. Rejected as the long-term path; kept only for the existing
  session launcher.
* **Spawn by boot-module name.** Ties process creation to Limine modules; programs loaded from TFS
  would need a second call. A memory object covers both.
* **fork/exec.** Copies authority by default, the opposite of explicit grants; also needs
  copy-on-write address spaces. Rejected (Linux personality can emulate it later in user space).
* **Map the caller's object read-only into the kernel and parse in place.** Saves a copy, but the
  caller can change the headers between check and use. Rejected.
* **Blocking `process_wait`.** Fits shells, but every new blocking call adds to the ADR-0029 wait
  problem; a notification binding composes with the wait set.

## Consequences and accepted drawbacks

* Two syscalls and two capability kinds in the kernel; the spawner budget and the copy-in are new
  failure paths to test. The `process_spawn` self-test covers a full start and exit, grant
  rules, refusals, kill, `KILL_ON_CLOSE` with a derived copy, and budget exhaustion and return.
  Still to add: out-of-memory injection at each allocation, and a header change while a spawn runs.
* Each spawn copies the image once (a 1 MiB program costs 1 MiB of copying); there is no
  page sharing between processes running the same program until copy-on-write objects exist
  (ADR-0029 gap 9).
* No signature check on spawned images yet. Whoever holds a spawner and a writable memory object
  can run any code it can write, with at most the capabilities it holds itself. That is the same
  authority it already has, so it is not an escalation, but it is not the end state either.
* Memory is bounded per child and by the budget, not by a global per-user quota, which is still
  "moved, not yet done" in the roadmap.

## Open questions

* Where image signature checks go (this call, or the supervisor only).
* Whether the supervisor, once it exists, may give a narrowed spawner to apps (for
  `std::process::Command`), and with what budget.
* The read-only capability for a system-wide process list (`ps`, `mem`, `log`) for the shell.

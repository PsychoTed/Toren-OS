# Capabilities

Status: 0.5 steps 1–4 implemented (tables, rights, derivation, revocation, budget, syscalls 10–14 in [ABI.md](ABI.md); `kernel/src/cap.rs`; transfer over IPC and notifications in [IPC.md](IPC.md); `cap list` in the shell) (implementation choices in [ADR-0023](adr/0023-capabilities-and-ipc-implementation.md)). Object kinds today: endpoint, notification, memory object, input queue, input source, PCI device, power, spawner, process, console, system-info, launcher, console-host (ABI 0.33), virtual-machine creator and virtual machine (ABI 0.51), new-code (ABI 0.56) and clock (ABI 0.63); the `once` flag exists (DOS-060). Invariants I1–I5 and I9 in
[SECURITY_MODEL.md](SECURITY_MODEL.md) are the requirements. Binary representation is stated in [ABI.md](ABI.md).

## What a capability is

A capability is an unforgeable handle to an object, with a set of permissions. The process
sees only a small integer (an index into its own capability table, like a file descriptor). The entry
itself resides in the kernel and cannot be read or modified by the process.

Objects can be: memory region, address space, thread, IPC endpoint, interrupt, MMIO region, DMA region,
timer, and objects provided by user-mode services (file, directory, volume, network socket,
window). For the latter, the capability is a handle to an IPC endpoint at the service plus a *badge*
that the service uses to know which of its objects it refers to. Badges exist since ABI 0.39 (ADR-0037): the
service mints them with `cap_badge` (46) and reads the badge of each call with `ipc_badge` (47); see
[ABI.md](ABI.md).

## What the kernel holds and what the services hold

The audit suggested that every capability should carry object, operation, validity duration, delegation,
scope, revocation, origin and resource limit. All those properties shall exist for the user,
but **not everything should reside in the kernel**, because then the kernel grows (principle 4). Split:

| Property | Where it lives | How |
|---|---|---|
| Object | The kernel | Pointer to kernel object or endpoint + badge |
| Operations (permissions) | The kernel | Bitmask: read, write, execute, map, grant, revoke, ... Can only shrink on delegation (I3) |
| Delegation | The kernel | Flag `transferable`. Without it the capability cannot be passed on (I4) |
| One-shot | The kernel | Flag `once`: consumed on first use. Cheap to support |
| Revocation | The kernel | Derivation tree (see below) |
| Origin | The kernel | Who created the entry (process ID today; service identity when services exist), for `cap list` and log |
| Scope (file, directory, volume) | The service | The filesystem service knows what the badge points to |
| Validity duration (session, 30 s) | The service / powerbox | The service revokes when time has expired. No timer per capability in the kernel |
| Resource limit (memory, bandwidth, storage) | Dedicated budget objects | Memory budget and CPU budget are dedicated capabilities that the kernel accounts against. Storage quota is held by TFS |

## Lifecycle

1. **Create:** the kernel creates capabilities to kernel objects when the object is created. A service creates
   capabilities to its own objects by minting badges on its endpoint.
2. **Derive (diminish):** a process can create a copy with fewer permissions, e.g. read-only from
   read-write. The copy becomes a child in the derivation tree.
3. **Transfer:** sent in an IPC message (see [IPC.md](IPC.md)). Requires `transferable` and
   the permission `grant`.
4. **Use:** every syscall looks up the handle in the process's table and checks
   permissions before anything is done (I1).
5. **Revoke:** whoever holds the `revoke` permission on a capability can revoke all its
   descendants. When the call returns, none of them work (I5).
6. **Close:** the process releases its handle. When the process dies, all are released.

## Revocation

- Every derivation and transfer is recorded in a **derivation tree** (like seL4's CDT).
  Revoking a node invalidates all nodes below it.
- **Capabilities in transit:** a capability sitting in an as-yet undelivered IPC message is a
  node in the tree. If revoked, it is delivered as an invalid handle, and the recipient receives the error code
  `CAP_REVOKED` when it is used.
- **Shared memory:** if a memory capability is revoked, the mapping is removed in all address spaces and the TLB
  is flushed on all cores that run the program (TLB shootdown) before the revocation returns.
- **DMA:** if a DMA capability is revoked, the IOMMU mapping is removed and the IOTLB is flushed before the revocation
  returns. When a driver crashes, revocation is not enough: the device is also silenced, and without
  IOMMU the buffers are quarantined (see [HARDWARE_PORTABILITY.md](HARDWARE_PORTABILITY.md), "When a
  driver crashes").

### The limit of revocation

**Revocation cannot make read data unread.** If a program has read a file, or copied the contents
into its own memory, the copy remains after the capability has been revoked. Revocation stops
*future* access, nothing else. This shall be stated in the interface where the user withdraws a
permission, so that no one believes otherwise.

## Transparency: `cap list`

The user shall be able to see what permissions a program has *now*, not only what it once asked for:

```
$ cap list --process 1042
PROCESS: ImageEditor   PID: 1042   PUBLISHER: (verified package identity)

RESOURCE        ACCESS    VALIDITY        ORIGIN
---------------------------------------------------------
image.png       read      session         file picker
output.png      write     one operation   file picker
display         render    session         window service
audio           -         -               -
network         -         -               -
camera          -         -               -
microphone      -         -               -
```

The same information is available as `cap list --json` and in the future graphical interface.

**Today (0.5, the kernel's own view).** The example above needs the services (file picker, window service)
and package identities that come later. What the kernel knows already is shown by `cap list [pid]`: per
process the budget used, and per handle the object kind and number, rights, flags, derivation depth and
origin (the process that created or derived it, kept when it is transferred; `kernel` for 0). A revoked
handle is listed as revoked until the process closes it. Illustration (no built-in program holds
capabilities yet, so today the list is empty outside the self-tests):

```
$ cap list
PID 3  ipc-demo  2 created, of 4095
  HANDLE     KIND          OBJECT  RIGHTS                 FLAGS              DEPTH  ORIGIN
  0x1        endpoint           4  grant,revoke,send,receive transferable    0  PID 3
  0x10002    revoked
```

Object numbers are counters per kind, never kernel addresses (they would reveal the KASLR layout).
`cap list --json` gives the same per process (`pid`, `name`, `budget_used`, `budget_max`, `caps` with
`handle`, `revoked`, `kind`, `object`, `rights`, `flags`, `depth`, `origin_pid`).

## Permissions that survive reboot

Capabilities in the kernel live only as long as the process lives. That a program "gets to keep" access to
a folder between runs is saved by the powerbox service, linked to the program's **package identity +
verified publisher** (see [IDENTITY.md](IDENTITY.md)), so that another program with the same name cannot
inherit them.

## Requirements before v0.5: protection against resource abuse

The derivation tree costs kernel memory for every capability, and a process creating huge amounts of
derived capabilities could consume the kernel's memory or make revocation very expensive. Therefore the
following are **requirements before the capability system is implemented**, not open questions:

1. **Per-process budget:** every capability entry and every node in the derivation tree is deducted from a
   budget given to the process (a part of its memory budget, see MEMORY.md). Empty budget returns `NO_MEMORY`,
   never exhausting the kernel's shared memory.
2. **Creator pays:** a derived capability given to someone else is charged to the one who
   derived it, so that one process cannot fill another process's budget.
3. **Limit on tree depth** (proposal: 64 levels), so that a chain cannot be made arbitrarily long.
4. **Preemptible revocation:** revocation of a large tree is done in steps that can be interrupted and
   resumed (as in seL4), so that it does not lock the kernel. I5 still holds: the call returns
   only once all descendants are invalid.
5. **Test:** a process attempting to create as many capabilities as possible shall be stopped by its budget
   without other processes being affected (TESTING.md).

## Open questions

- How are capabilities that a service holds *for* a program (e.g. the filesystem's open files) displayed? Requires
  a common introspection protocol for services.
- Formal model (TLA+/Lean) of the tree and I3–I5 before implementation?

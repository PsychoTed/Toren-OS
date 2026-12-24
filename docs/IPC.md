# IPC: communication between processes and services

Status: synchronous endpoints (0.5 step 2) and notifications (0.5 step 3) implemented (syscalls 15–20 in [ABI.md](ABI.md), `kernel/src/ipc.rs`); shared memory objects since ABI 0.7 (`mem_create`, `mem_map_object`, [ABI.md](ABI.md)); implementation choices in [ADR-0023](adr/0023-capabilities-and-ipc-implementation.md). In a microkernel, IPC is what determines whether
the system is fast or sluggish, so the form shall be decided before the first service is written.

## Three mechanisms

| Mechanism | For what | How |
|---|---|---|
| **Call/reply** (synchronous) | Small requests: "open", "read metadata", "resize" | `call(endpoint, message)` blocks until the service replies. Short message (proposal: up to 4 KiB) + up to 4 capabilities |
| **Notification** (asynchronous) | "Something happened": interrupt, data available, timer | One bitfield per notification object. The sender never blocks. Carries no data |
| **Shared queues** (asynchronous, bulk) | Disk I/O, network packets, framebuffers | Ring buffers in shared memory (like io_uring/virtio). The kernel is not involved per message, only on wakeup via notification |

The rule: the kernel copies only short messages. Large data always goes via shared memory as a
capability (zero-copy, see [MEMORY.md](MEMORY.md)).

## Message format

```
Header (16 bytes, little-endian):
  u32 len        length of the data after the header (so header + data <= 4096)
  u16 protocol   which protocol (filesystem, network, ...)
  u16 version    protocol version
  u32 op         operation within the protocol
  u32 flags
Data: len bytes
Capabilities: 0–4 handles (transferred by the kernel, see CAPABILITIES.md)
```

Protocols are described in a language-neutral interface language (IDL), not as Rust types, so that programs in
other languages can talk to the services (see [ABI.md](ABI.md)). Choice of IDL is an open question.

## Errors and isolation (principle 7)

- **Malformed messages** (wrong length, unknown op, invalid handles) return an error code, never a crash in the kernel
  (I8) and shall not crash the service either. Each service's message parser is fuzzed (see
  [TESTING.md](TESTING.md)).
- **The service dies:** all pending calls return `PEER_DEAD`. A supervisor can restart
  the service. Clients must be able to reconnect.
- **The client dies mid-call:** the reply is discarded, capabilities in it are released.
- **Timeouts:** `call` can have a timeout, so that a hung service does not lock the client forever.
- **No unbounded buffering in the kernel.** A sender sending faster than the receiver reads
  blocks or receives `WOULD_BLOCK`. Otherwise a process can fill the kernel's memory.

## Performance

- Fast path for call/reply: switch directly to the receiver's thread without going via the scheduler
  (like seL4/L4). Target to measure in v0.5: call + reply under a few microseconds in QEMU, and under 1 µs on
  real hardware.
- Priority inheritance on call, so that a low-priority service does not block a high-priority client.

**Measured (0.5 step 5).** `make test` (case `selftest-bios`, 4 cores) runs 1000 calls of 8 bytes between
two user processes (`usertest::ipc_roundtrip_us`, the client times 5 batches of 200 with `clock_get`) and
prints the round trip (call, receive, reply and return, two address-space switches) as the mean of all
calls and the mean of the fastest batch. The fastest batch filters out some of the time the host takes the
virtual CPUs away: `make test` runs many QEMU instances at once, which inflates the numbers. In QEMU
**TCG** (no KVM, as in CI), fastest batch: **~60–160 µs on one core, ~0.2–1 ms across two** (the low end
when few instances run in parallel). That is far from the target above: there is
no fast path yet (the call hands its core over to the receiver, but the reply goes through the scheduler's round robin), and TCG itself is much slower than
hardware, so these numbers say little about real hardware. A measurement under KVM and on the test
machine comes with the fast path. Only the mean is measured; worst case and jitter (ADR-0018) need per-call
timestamps and come with the real-time work. Before DOS-039 a call across cores took a whole timer tick
(10 ms): that is what this measurement found first.

## Open questions

- IDL: own minimal format, Cap'n Proto schema, or something WIT-like (WebAssembly Component Model)?
- Should the message limit be 4 KiB or smaller (registers only) for the fast path?
- How are services named at startup? Proposal: no global namespace, init gives each process the
  endpoints it should have.

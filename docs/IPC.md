# IPC: communication between processes and services

Status: synchronous endpoints implemented in 0.5 step 2 (`ipc_call`, `ipc_recv`, `ipc_reply` in [ABI.md](ABI.md), `kernel/src/ipc.rs`); notifications and shared memory follow (implementation choices in [ADR-0023](adr/0023-capabilities-and-ipc-implementation.md)). In a microkernel, IPC is what determines whether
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
  u32 len        total length of data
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

## Open questions

- IDL: own minimal format, Cap'n Proto schema, or something WIT-like (WebAssembly Component Model)?
- Should the message limit be 4 KiB or smaller (registers only) for the fast path?
- How are services named at startup? Proposal: no global namespace, init gives each process the
  endpoints it should have.

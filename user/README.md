# Toren native IPC prototype

`libtoren` wraps ABI 0.5 capabilities, endpoint calls and notifications. It
has no heap dependency. Its non-Toren syscall backend returns `NotSupported`
so decoders and descriptor handling can be tested on a Linux host.

```sh
cargo test --locked --manifest-path user/Cargo.toml
cargo test --locked --manifest-path gui/proto/Cargo.toml
RUSTFLAGS="-C relocation-model=static -C link-arg=--image-base=0x400000" \
  cargo build --locked --manifest-path user/Cargo.toml --release --target x86_64-unknown-none
python3 user/check-elf.py user/target/x86_64-unknown-none/release/ipc-demo-{client,server}
```

The loader must place the TSB1 startup block within one 4096-byte page. The `ipc-demo` handle
needs RECEIVE on the server and SEND + GRANT on the client. A sender must
remain alive during startup so the server can block waiting for the client.
The client derives a transferable SEND-only notification handle for the
server. A successful client prints `ipc-demo: OK` and exits with code zero.
The kernel-side launcher and shared memory are separate work.

## Demo protocol

Protocol 1, version 1. The 16-byte header described in IPC.md counts payload
bytes in its length field. Flags are zero. Request and success reply share
the same operation.

| Op | Request | Reply |
| --- | --- | --- |
| 1 | Little-endian u32 | Request value plus one |
| 2 | Bytes | Identical bytes |
| 3 | Empty, one notification handle | Empty, after signaling bit 1 |
| 0xffffffff | Reserved | Little-endian u32 error code 1 |

If the caller offers less than 20 bytes for a failed request, the server
returns an empty reply. Received capabilities are closed after each request.

The native GUI IPC demo attaches one memory-object capability to `RegisterBuffer` in
IPC slot zero. It transfers only READ and MAP. Submit sends a registered buffer
ID. The server maps the object
read-only and copies the frame into private scratch memory for verification.
The server unmaps the object before replying with `Released`, after which
the client can overwrite and resubmit it.

In Toren, run `session gui-control-server gui-control-client gui-control-client-alt`
to see two fixed 192 × 80 client windows. The compositor paints each copied
frame in its endpoint's rectangle and reports `Presented`. The `pair` demo
remains headless and reports `Discarded`.

`python3 user/check-gui-control.py build/toren-x86_64.iso` checks both windows
against a QEMU framebuffer dump. For the shared budget case, build with
`make iso USER_FEATURES=gui-control-server/test-budget,gui-control-client/test-budget`
and run the script with `--test-budget`. This build allows three registrations
total and two per client. Both clients stay connected while the fourth
registration is rejected.

After startup, GUI control clients can enumerate the output list with
`GetOutput { index }` (opcode 18), starting at zero. Each reply uses opcode 19
and gives a nonzero output ID, signed desktop position, and pixel dimensions.
A reply with no descriptor ends the list. Headless sessions have an empty
list. The current display capability supplies one output at (0, 0), and the
demo presents on that output.

`gui-control-pixels.rs` contains the demo's audited raw pixel access. In both
static, single-threaded executables, the demo keeps the 16 MiB range starting
at `0x1000_0000` free for pixel objects, outside the ELF image and stack.
This is a demo address-layout convention. The range is mapped only on demand
and the kernel rejects a map that overlaps existing pages. Pixel access uses raw volatile byte operations on the OS mapping and
never forms Rust references to the shared bytes.

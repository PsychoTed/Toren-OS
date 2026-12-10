# Toren GUI toolkit

This crate is the first headless slice of ADR-0019 and ADR-0020. It draws one
window with two buttons, tracks keyboard focus and exposes the window and its
buttons as a semantic tree. Labels use message IDs with English and Swedish text.
The core is `no_std` with `alloc`, uses CPU rendering, and forbids unsafe code.

Run the host tests from the repository root:

```sh
cargo test --locked --manifest-path gui/Cargo.toml
cargo run --locked --manifest-path gui/Cargo.toml --example snapshot > /tmp/toren-gui.ppm
```

The example writes an RGB snapshot. The tests cover the same UI with keyboard
input, pixel comparison, invalid sizes and damage, unready buffers, delayed
release, discarded frames, hiding and reconnecting. The simulated compositor
advances each frame explicitly. It can hold a submitted buffer without blocking
the other buffer. When both buffers are held, the client waits for a release.

The headless surface models one client and one surface. Its two buffers are
allocated at creation and no submitted buffer can be reused before release or
peer loss. Present and discard are exclusive terminal outcomes for a submission.
Release is a separate event. The headless driver controls when these events arrive.
Frame identifiers stay distinct across reconnection within the same surface.
After reconnection the application invalidates the window to request a redraw.

The Linux window backend, event fuzzing and Toren IPC backend are still planned.
The snapshot example runs on Linux and exercises the headless backend.

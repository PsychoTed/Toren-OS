# Toren GUI toolkit

This crate is the first toolkit slice of ADR-0019 and ADR-0020. It draws one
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
The Linux demo and the scheduled headless tests use `Demo::surface_event`
and `Demo::draw_scheduled`. After a draw request, buffer pressure pauses
submission until a release notification. Input can still update focus, and
the next submission draws the latest state. An older frame's discard does
not invalidate a newer submission. Peer loss clears old draw requests and
pending clicks. A replacement connection needs a fresh draw request before
the application redraws.

## Linux window demo

Install the SDL2 development package (`libsdl2-dev` on Debian or Mint), then run:

```sh
cargo run --locked --manifest-path gui/linux/Cargo.toml
cargo run --locked --manifest-path gui/linux/Cargo.toml -- --sv
SDL_VIDEODRIVER=offscreen cargo test --locked --manifest-path gui/linux/Cargo.toml
```

Tab and Shift+Tab move focus. Enter or Space prints the focused button's
action to the terminal. Clicking a button moves focus to it and activates it
when the left button is released inside it. The demo uses the same UI and buffer lifecycle as
the headless tests, copying committed pixels into an SDL texture before
releasing the buffer. Its presentation timestamp records the return from
SDL's present call. SDL does not provide a scanout timestamp here.
Minimizing suppresses drawing until the window is restored.

The headless suite also generates sequences of keyboard and surface events,
including buffer pressure and peer recovery. The Toren IPC backend and
fuzzing of its wire format depend on the user-mode IPC interface.

The `gui` GitHub Actions workflow runs the host tests, the SDL offscreen
window test, formatting and lint checks, and freestanding builds for x86-64
and AArch64. For a desktop smoke test, open the demo, use Tab and Enter,
click a button, minimize and restore the window, and close it.

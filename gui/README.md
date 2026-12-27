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
Release is a separate event. The headless driver can copy a ready frame,
release its buffer, then report the outcome after the buffer has been reused.
The client backend allocates frame IDs that are unique for the process
lifetime and tags events at their source with a connection generation.

The Linux demo and the scheduled headless tests use `Demo::surface_event`
and `Demo::draw_scheduled`. The backend sends an initial draw request when
a connection is established and when a hidden surface becomes visible.
Each request can produce one submission. If the surface is waiting for a
buffer, a release can wake it. A client-wide budget wait requires a budget
notification. Input can continue updating focus in either case.

Peer loss clears old draw requests and pending clicks. An older frame's
discard leaves a newer submission intact. Events from earlier connection
generations cannot alter the replacement surface.

## Linux window demo

Install the SDL2 development package (`libsdl2-dev` on Debian or Mint), then run:

```sh
cargo run --locked --manifest-path gui/linux/Cargo.toml
cargo run --locked --manifest-path gui/linux/Cargo.toml -- --sv
SDL_VIDEODRIVER=offscreen cargo test --locked --manifest-path gui/linux/Cargo.toml
```

Tab and Shift+Tab move focus. Enter or Space prints the focused button's
action to the terminal. Clicking a button moves focus to it and activates it
when the left button is released inside it. The demo uses the same UI and
scheduler as the headless tests. Its SDL adapter copies committed pixels into
a texture, presents, and releases synchronously in the interactive demo.
The shared lifecycle scenario drives the same staging buffers and scheduler
through both headless and SDL presentation. It holds and discards frames,
forces buffer pressure, and recreates the SDL renderer on simulated peer
loss. SDL tests read back the back buffer immediately before presentation. Its presentation timestamp records the return from
SDL's present call. SDL does not provide a scanout timestamp here.
Minimizing suppresses drawing until the window is restored.

The headless suite generates keyboard and surface events through the scheduler
and compares the last presented pixels with a fresh render of the final focus. The Toren IPC backend and
fuzzing of its wire format depend on the user-mode IPC interface.

The `gui` GitHub Actions workflow runs the host tests, the SDL offscreen
window test, formatting and lint checks, and freestanding builds for x86-64
and AArch64. For a desktop smoke test, open the demo, use Tab and Enter,
click a button, minimize and restore the window, and close it.

## Desktop composition prototype

Run the two-app SDL example with:

```sh
cargo run --locked --manifest-path gui/linux/Cargo.toml --example desktop
```

Click either app to focus it and bring it forward. Tab and Enter operate
inside the focused app. Arrow keys move that app, including partially past
the desktop edge. Drag the title bar with the left mouse button to move an
app. The focused title bar is cyan in this demo. Click inside the app to use its controls.
The terminal prints the app number for each action.
Clicking the desktop clears keyboard focus.

Both apps are local simulations in one SDL window. The compositor owns
placement, clipping, stacking and input routing. The two apps supply pixel
buffers using the existing toolkit. This example exercises composition
before the Toren userspace process and IPC integration.

In the desktop example, F2 toggles app 1 and F3 toggles app 2. Closing the
focused app hands focus to the remaining app. Reopening creates a fresh
client and brings its surface to the front. These shortcuts simulate the
surface lifecycle of connecting and disconnecting clients.

### Window commands

Backends expose `WindowControl::answer_close` and `set_title`. The title
takes localized UTF-8 and truncates it at a complete scalar within 128
bytes. `CloseRequested` carries the serial to answer. `Configure` carries
the size, state, and wire serial used by the backend for acknowledgments.
`SurfaceClosed` ends drawing and releases app-side state. The Toren control
adapter in `gui/proto` filters window events by connection generation and
does not own the pixel buffer lifecycle. The allocation-free toolkit build
disables the default `headless` feature.

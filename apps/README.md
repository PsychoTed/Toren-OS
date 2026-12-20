# apps: programs on the app toolkit

Apps built on `toren-gui`'s declarative toolkit (ADR-0033). This is a Cargo
workspace of its own: the toolkit needs a heap, and in the `user/` workspace
Cargo would turn its `app` feature on for every program that uses
`toren-gui` (the compositor, the terminal), which have none.

| Crate | What it is |
| --- | --- |
| `toren-app` | The Toren backend (ADR-0033 step 5): `toren_app::run(start, name, app, translations)` runs one `App` in one compositor window. It owns the heap (16 MiB), a UI thread with a 1 MiB stack, the window protocol (configure, shared pixel buffers, frame credit, close, reconnect after a compositor restart), keys, pointer buttons and app timers, and follows the user's theme and language from the settings service live. |
| `calculator` | The first app (step 6): exact decimal arithmetic (16 significant digits, no binary floating point), keyboard and keypad, Fluent texts in `i18n/` (en and sv by hand, de and fr machine-translated). |

Every visible text goes through Fluent (CONTRIBUTING rule 6): `i18n/en.ftl`
is the source, the build script turns its IDs into Rust constants and
checks every translation's syntax, and `tools/check-i18n.py` checks that
`sv`, `de` and `fr` have the same IDs.

## Documentation

The app API is the rustdoc of two crates, built with different settings,
so one command builds both:

```sh
make app-docs
# toolkit: gui/target/doc/toren_gui/app/index.html
# backend: apps/target/x86_64-unknown-none/doc/toren_app/index.html
```

That runs these two (one `cargo doc` cannot select both packages: they are
in different workspaces):

```sh
# The toolkit: widgets, App, Ui, keys, timers. The `app` feature without
# the headless default.
cargo doc --manifest-path gui/Cargo.toml -p toren-gui --no-default-features --features app,bundled-font --no-deps
# The Toren backend: `toren_app::run`, the program template, the heap.
# It only exists for the Toren target; a host build shows almost nothing.
cargo doc --manifest-path apps/Cargo.toml -p toren-app --target x86_64-unknown-none --no-deps
```

Start with `toren_gui::app` (a whole app as a tested example) and the
crate page of `toren_app` (every file a new app needs: `Cargo.toml`,
`build.rs`, `main.rs` with the entry point and the generated message IDs).
ADR-0033 and [docs/API.md](../docs/API.md) explain the design around it.

## Adding an app

`toren_app`'s crate documentation has the program template. Today an app
also needs its name in four lists before it shows up in Toren (GUI-083 and
GUI-094 track replacing them with a manifest):

- `members` in `apps/Cargo.toml` and `APP_PROGRAMS` in the `Makefile`
  (built and copied to `/boot/user/`), plus a `module_path` line in every
  entry of `limine.conf` that lists `calculator`;
- `TOOLKIT_APPS` and `APPS` in `kernel/src/session_launcher.rs` (the shell
  and the launcher may start it, with a window);
- `APP_IDS` in `user/gui-control-server/src/launcher.rs` and an entry in
  `menu_tree.rs` (the Apps menu).

## Build, test, run

```sh
cargo test --manifest-path apps/Cargo.toml          # logic and toolkit, on the host
make iso                                            # builds apps/ with the rest
make iso APP_FEATURES=calculator/test-trace         # apps print their semantic tree
python3 apps/check-calculator.py build/toren-x86_64.iso
```

In Toren: `session --desktop gui-control-server calculator`. The kernel
gives a toolkit app (`TOOLKIT_APPS` in `kernel/src/session_launcher.rs`) its
window, the keyboard layout as argument and the read-only `settings-read`
endpoint.

## Known limits (next steps)

- Window sizes: an app proposes its size in logical pixels with
  `App::window` (`WindowSpec`, default 600 x 400 width x height); the
  compositor clamps it and the user can resize, maximize and go fullscreen
  (ADR-0033 section 8).
- Adding an app still needs a kernel change: its name must be in
  `TOOLKIT_APPS` and `APPS` in `kernel/src/session_launcher.rs`,
  or the shell answers "Unknown program". A manifest the
  launcher reads is planned so that this goes away.
- The loop polls every 16 ms while idle, like the terminal (a parked
  `WaitEvent` cannot be woken by the settings watcher). It wakes earlier
  for an app's timers (`App::timers`).
- The mouse wheel reaches the backend but no widget uses it yet.

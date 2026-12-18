# apps: programs on the app toolkit

Apps built on `toren-gui`'s declarative toolkit (ADR-0033). This is a Cargo
workspace of its own: the toolkit needs a heap, and in the `user/` workspace
Cargo would turn its `app` feature on for every program that uses
`toren-gui` (the compositor, the terminal), which have none.

| Crate | What it is |
| --- | --- |
| `toren-app` | The Toren backend (ADR-0033 step 5): `toren_app::run(start, name, app, translations)` runs one `App` in one compositor window. It owns the heap (16 MiB), a UI thread with a 1 MiB stack, the window protocol (configure, shared pixel buffers, frame credit, close, reconnect after a compositor restart), keys and pointer, and follows the user's theme and language from the settings service live. |
| `calculator` | The first app (step 6): exact decimal arithmetic (16 significant digits, no binary floating point), keyboard and keypad, Fluent texts in `i18n/` (en and sv by hand, de and fr machine-translated). |

Every visible text goes through Fluent (CONTRIBUTING rule 6): `i18n/en.ftl`
is the source, the build script turns its IDs into Rust constants and
checks every translation's syntax, and `tools/check-i18n.py` checks that
`sv`, `de` and `fr` have the same IDs.

## Build, test, run

```sh
cargo test --manifest-path apps/Cargo.toml          # logic and toolkit, on the host
make iso                                            # builds apps/ with the rest
make iso APP_FEATURES=calculator/test-trace         # apps print their semantic tree
python3 apps/check-calculator.py build/toren-x86_64.iso
```

In Toren: `session --desktop gui-control-server calculator`. The kernel
gives a toolkit app (`TOOLKIT_APPS` in `kernel/src/session_launcher.rs`) its
window, the keyboard layout as argument and the `settings` endpoint.

## Known limits (next steps)

- The window gets the session's shared size (192 x 80 for `session`), too
  small for the buttons: a per-window size request (protocol op 31) is next.
- Not in the Apps menu yet; only one launched app at a time today.
- The `settings` endpoint can also set system settings; apps should get a
  read-only one (GUI-082, issue #440).
- The loop polls every 16 ms while idle, like the terminal: a parked
  `WaitEvent` cannot be woken by the settings watcher.
- `toren_settings::Language` has only en and sv; de and fr files exist but
  cannot be selected yet.

### GUI: toolkit gaps found by Ion Weave (GUI-112, GUI-113, GUI-114, GUI-116, GUI-117, GUI-118)

- Key releases reach apps (GUI-116): `Ui::key` dropped every release, so a game could not tell when a
  held arrow went up. New `App::key_release` gets the release of each key whose press went to
  `App::key` (default: nothing, so press-only apps are unchanged); repeats are more presses; the input
  reset and a focus loss release every key the app still holds.
- Window focus and minimize for apps (GUI-112): GUI protocol 13 adds `SelectActivity` (op 42) and
  `Activity { focused, minimized }` (op 43, opt-in, only the latest state). The compositor reports the
  key target and minimized windows; `toren-app` selects it and the toolkit calls the new
  `App::activity`.
- Timers and scale documented with tested examples (GUI-117, GUI-118): when a timer starts before the
  first `Ui::tick`, and `Ui::new`/`resize` sizes are physical buffer pixels.
- Apps menu in QEMU checks (GUI-114): with `test-trace` the compositor prints `gui-menu: <group>
  <entry>` after each menu key; `apps/toren_qemu.py` `Toren.launch(id)` opens an app through the menu
  by keyboard.
- Frame cost (GUI-113): `test-trace` app builds print a `stats` line every two seconds (timers,
  frames, draw, submit, trace, frame-credit wait). Ion Weave's 3-7 frames a second in QEMU are the
  emulator (about 55 ms each to draw, copy and trace a frame without KVM); the same frame costs 2.4 ms
  on the host. Budget and method in the canvas rustdoc and `apps/README.md`; ADR-0033 no longer claims
  partial repaint.

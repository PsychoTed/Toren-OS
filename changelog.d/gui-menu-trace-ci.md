### Apps CI: the Apps menu trace for Toren.launch (GUI-120, GUI-121)

- Compositor feature `test-menu-trace`: only the `gui-menu: <group id> <entry>` line after every Apps menu key. `test-trace` includes it, but also turns F11 into an injected input overflow and F12 into an input failure (for `user/check-gui-control.py`), which restarts the desktop.
- GUI-121 was that injection, not a fullscreen bug: `apps/README.md` told app checks to build with the full `test-trace`. The README, `apps/toren_qemu.py` and the apps CI ISO now use `test-menu-trace`, so `Toren.launch` works in CI (GUI-120) and F11 keeps its real meaning.
- `apps/check-calculator.py` opens the calculator through the Apps menu and checks that F11 fills the output with no input fault.

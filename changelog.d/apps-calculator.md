### Apps: Toren toolkit backend and the calculator (ADR-0033 steps 5 and 6)

- New `apps/` workspace for programs on the toolkit, with its own CI workflow (`apps.yml`).
- `toren-app` runs one toolkit `App` in a compositor window: heap, a UI thread with a 1 MiB stack,
  shared pixel buffers, resize, close, reconnect, keys and pointer (`SelectPointer`), and the
  user's theme and language followed live through the settings service.
- `calculator`: exact decimal arithmetic (16 significant digits), keyboard and keypad, decimal
  comma in Swedish, German and French, Fluent texts in en/sv (by hand) and de/fr (machine-translated).
- The kernel starts toolkit apps in a session with the keyboard layout and settings access
  (`session --desktop gui-control-server calculator`); the boot entries carry the module.
- QEMU check `apps/check-calculator.py`: keypad 7 + 5 Enter shows 12, and `lang sv` relabels the
  open window at once.

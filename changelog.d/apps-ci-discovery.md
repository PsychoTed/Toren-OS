### Apps: CI finds every app by its manifest (GUI-111)

- The `apps` job names no app any more: `tools/app-ci.py` checks the release ELF of every
  `apps/<id>/app.conf`, builds one ISO with every app's `test-trace` feature and runs every
  `apps/check-<id>.py ISO`. Adding an app or its QEMU check needs no workflow edit (ADR-0036).
- `apps/check-calculator.py` checks display scale 100 and then 125 unless `--scale` picks one.
- A `check-<id>.py` with no matching manifest fails CI.
- `apps/README.md` "CI: how an app gets tested": workspace-wide checks, the per-app opt-in
  convention and the commands to run before pushing.

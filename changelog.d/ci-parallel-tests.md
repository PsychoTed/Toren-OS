### CI: the same tests, less waiting

- The GUI checks run in five parallel jobs (`user/gui-checks.sh`) and the QEMU cases in three (`TEST_SHARD` in `tests/run.sh`). Every check and case still runs, with the same ISO, one at a time where timing matters. The app checks in QEMU have a job of their own.
- Each workflow runs once per pull request and once on `main`, no longer twice for every push, and a new push cancels the checks of the commit it replaces.
- Pull requests reuse third-party crates compiled on `main`. `main` itself always builds from scratch.
- Pull requests that only change documentation skip the QEMU cases. The required check `qemu` now sums up the QEMU jobs and `kernel-lint`, and always reports.
- `docs/THEMES.md` triggers the user workflow, whose host tests read it.

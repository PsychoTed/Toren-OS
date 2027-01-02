### The hardware test stick builds again

- `make img-hwtest` stopped where `build/` was empty, as in the workflow that publishes the stick: the installer was given the test's start
  menu before it was written. And the system that the installer copies to a disk, a file of its own since #1344, filled the stick's start
  partition. The installer has the ordinary menu now, and its files are not on the stick, where nothing installs.
- The workflow looked for the saved log 64 MiB too early, since the start partition grew. Its check is `tests/hwtest-stick.sh` now, and
  every change to the kernel builds the stick and starts it in QEMU.

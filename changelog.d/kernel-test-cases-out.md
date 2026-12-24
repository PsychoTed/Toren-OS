### Kernel: test cases out of the kernel that ships
- The cases that type into the shell, install, and read and write disks are now in a kernel of their own (cargo feature
  `test-cases`, `make kernel-cases`), with the same checks as before. The release kernel goes from 732 to 664 KiB.
- New case `install-by-hand`: the ISO of `make iso`, unchanged and with only a keyboard, installs an encrypted system, which
  then starts from the disk, is unlocked, keeps a file and turns itself off.
- `make iso`, `make update-file` and `make iso-hwtest` refuse a kernel with the test cases in it, and the first two one with
  more than 12 KiB of test mode (`tests/check-shipped-kernel.py`).
- `make kernel-lint` fails on unused code and values, also in the self-tests: one was a check whose result nothing read.

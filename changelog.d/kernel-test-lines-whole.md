### Lines of the test cases come out whole

- The kernel's `TEST:` lines held no lock, so what a program said at the same moment could come into the middle of one. `tests/run.sh` then did not
  find it, and the case failed though it had passed (#1336).

### Tests: timer cases independent of host load (DOS-057)
- The `timer-*` QEMU cases failed now and then under host load (`timer-cpuid-*`: "expected timer
  reference cpuid" or "CPUID cross-check did not reject"; `timer-pm`). Cause: under TCG every guest
  clock follows host time, so when the host deschedules the vCPU thread inside a sample's bracket
  (seen: 27 µs to 3.8 ms against a 20 µs limit) the kernel rejects that sample, as designed. With 4 of
  7 rejected there is no quorum and the kernel falls back to the next reference, also as designed, so
  the case saw another source. Not a kernel bug: the kernel's choice was right each time.
- These cases now run with `-icount shift=2,sleep=off`: guest time comes from the instruction count.
  Under the same load (3 self-test QEMUs in parallel) 100 runs gave 0 failures and 0 rejected
  samples, against 1 failure in 100 before. No tolerance changed, no retries added.

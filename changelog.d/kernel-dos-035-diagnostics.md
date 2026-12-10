### DOS-035: `parked-bios-smp20` timing out in CI
- **Finding:** `parked-bios-smp20` sometimes times out in CI (180 s), since roughly the merge of #42.
- **Cause:** no hang. The register dump at the timeout (below) showed one core in `tlb_shootdown` and
  four waiting for the stack lock, the rest idle; a real deadlock would have been stopped by the
  shootdown's 2 s timeout (DOS-024). Green CI runs already took 125–179 s of 180: the case was simply
  too slow on the CI machine. Locally, with the case on two host cores, `spawn_smp`, `map_new_smp` and
  `thread_exit_race` took 21–25 s each. The cost was TLB shootdowns: each kernel stack (4 pages) was
  freed with one shootdown per page, and each shootdown waits for all 16 cores, with the stack lock
  held.
- **Fix:** `paging::unmap_range` removes a range with one shootdown (at most 64 pages at a time) and
  gives the pages back only when all cores have acknowledged; `mm::stack` uses it. The case takes 51 s
  locally instead of 111–114 s (two host cores, same test, same checks). No tests are changed or
  loosened, and the timeout is the same.
- **Time per self-test** is printed in test mode (`ms=`), so a case approaching the limit shows.
- **At a timeout** `tests/run.sh` fetches (through the QEMU monitor, `tests/qemu_hang.py`) each core's
  RIP 30 s before QEMU is stopped and prints the function (with inlined callers) per core. Test mode
  prints `TEST: kaslr exception=...` first, so the KASLR shift can be computed. Checked locally with a
  hang provoked by running 16 cores on one host core.
- **`paging_smp`** prints the thread list (name, state, core, tick) if no thread has finished within
  20 s, and then keeps waiting (the frames must not be freed while a thread may use them).
- **`ap-alloc-fail`** has also given sporadic triple faults in CI before the kernel printed anything
  (empty serial console). The case now logs every interrupt and exception in QEMU (`-d ...,int`, only
  that case: the log becomes about 20 MB), and on failure the exception chain (`check_exception`,
  `Triple fault`) is printed in the CI log.

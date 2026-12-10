### Fixed: a pinned thread could be starved
- The scheduler's round robin had **one cursor for all cores**. When each core had its own spinning
  thread, the other cores kept moving the cursor to their threads, and a core whose thread came after
  them in the table always found its own thread again before a pinned thread earlier in the table: the
  pinned thread never got to run (seen for 20 s with 16 cores, in the new test for DOS-030). Now each
  core has its own cursor, so a core reaches every thread it may run within one round of its own picks.
- **Test:** self-test `pinned_fairness` (42 self-tests): one pinned thread per core that sleeps and then
  must run within 2 s while as many unpinned threads as there are cores spin. Fails every time with the
  old scheduler and 16 cores (`parked-bios-smp20`), passes with the new one.
- Relevant to the real-time goals in ADR-0018 (RT1, RT5), but gives no guarantees yet: priorities and
  classes come in 0.5.

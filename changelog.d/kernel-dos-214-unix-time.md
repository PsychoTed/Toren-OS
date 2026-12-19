### Review finding DOS-214: file times are wall-clock time
- TFS stamped files with `clock_get` (time since boot), so every file looked written on
  1970-01-01 (seen on the Surface Pro 2 with `tfs-recovery`). ABI 0.37: `wall_clock_get` (34)
  kind 1 returns nanoseconds since 1970, from one CMOS reading carried on by the monotonic clock
  (the RTC is taken as UTC). `libtoren::unix_time_ns` / `file_time_ns`; `tfs-server` and the
  installer use it. Files written before keep their 1970 times.
- Self-test `unix_time` (77 self-tests): the date arithmetic and a live reading after 2024. The
  install cases fail if `tfs-recovery ls` shows a 1970 time on the installed disk.

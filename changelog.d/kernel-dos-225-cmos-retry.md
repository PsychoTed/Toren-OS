### Review findings DOS-225

- DOS-225 (#601): the CMOS clock read no longer reports "no RTC" when another CPU is reading it or the
  RTC update-in-progress flag is set. It now retries for up to 10 ms of monotonic time (the update
  window is at most ~2.2 ms) and takes the CMOS lock per sample, so waiting CPUs spin with interrupts
  on. The `unix_time` self-test now also runs the retry logic against a simulated RTC and clock
  (lock held, 2.3 ms update, update mid-sample, stuck flag, no clock yet), so the windows are hit
  every run instead of by chance.

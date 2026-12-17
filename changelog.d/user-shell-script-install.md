### Shell in user mode, step 4: script mode, `run --json` and `install` (ABI 0.30)

- `test=json` now runs its commands in the user shell's script mode
  (`script=json`: no prompt or echo; the shell prints the `TEST: json-begin`
  and `json-end` markers itself). `selftest --json`, a test of the kernel
  itself, is run by the kernel between the two parts, so the first `log`
  still holds the boot event. tests/check_json.py is unchanged.
- The demo programs `hello` and `ticker` are ELF boot modules now
  (user/demos) instead of assembly inside the kernel; the kernel's
  built-in program table is gone. The `programs` self-test runs the modules
  with the same checks (output, listing, exit 0, no leaks).
- ABI 0.30: spawn flag `CAPTURE_OUTPUT` keeps a child's `debug_write` text
  for its parent (at most 4096 unread bytes; more is dropped and reported),
  read with `process_ctl` op 5. `sys_info` kind 12 `clock` gives uptime,
  timer calibration and the RTC date; kind 10 gains console columns and
  rows. Launcher op 8 runs the installer with this boot's confirmation code
  and the typed text; the code never reaches the shell.
- The user shell gains `run --json` (same object as the kernel shell, plus
  `output_cut` when output was dropped), `ver`, `date`, `uptime` and
  `locale` with `--json`, `date` with the full date, the timer calibration
  in `uptime`, and `install`. `selftest`, `stress` and `crash` say which
  boot-line test case runs them (`test=selftest`, `test=stress`,
  `test=crash:<type>`).
- libtoren: `CAPTURE_OUTPUT`, `process_output`, `launch::install`,
  `sysinfo::kind::CLOCK`.
- Tests: the `process_spawn` self-test (elftest) reads a captured child's
  output in parts and checks that a child without the flag has none; its
  unknown-flag refusal now uses bit 2 (bit 1 is the new flag). The
  `user-shell` case covers the new commands, `run hello --json` included.
- Release kernel 584 -> 588 KiB (over the soft 512 KiB limit, as before):
  output capture, the clock record and the install op, less the built-in
  programs. The kernel shell is removed in step 5.

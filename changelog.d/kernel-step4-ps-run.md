### 0.4 step 4 B: `ps` shows processes, `run` starts programs
- **`run <program>`** (alias `start`) starts a built-in user-mode program as a new native process
  and returns at once; its output appears on the console. Programs: `hello` (one line, exit 0) and
  `ticker` (a line per second for 5 s). They are small assembler programs in the kernel image
  (`kernel/src/programs.rs`), copied into a new address space and checked like any image, until
  there is a filesystem to load programs from. `run` without a name lists them.
- **`run <program> --json`** waits for the program (at most 10 s) and returns one object with pid,
  status (`exited` + `code`, `faulted` + `vector`, or `running`) and the program's output, so a
  script gets the result instead of text mixed into the console.
- **`ps`** lists processes (pid, name, personality, threads, memory) above the threads, and each
  thread shows its process (0 = kernel). `ps --json` has a `processes` array and `pid` per thread.
  `sched::processes()` takes the references under the scheduler lock without allocating there.
- **Tests (51 self-tests):** `programs` (both programs exit with 0 and write exactly their output;
  `ticker` is listed by `sched::processes` with name, personality and one thread while it runs).
  `test=json` runs `run hello --json` and `tests/check_json.py` checks its exit code and output
  (checked: a wrong code fails).
- **Size:** kernel 316 KiB (step 4 A: 304), over the soft limit of 300 (hard 384): the `run` and
  `ps` code, the two programs, the new messages in both languages and the self-test. Nothing was
  removed to fit.

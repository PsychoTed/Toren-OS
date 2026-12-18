### Kernel: smaller thread start code
- `sched::spawn` and its variants box the closure in a thin generic wrapper and call one
  non-generic `spawn_boxed`: the start code is no longer copied for every closure type (41 copies).
  Same allocations and error paths. Release kernel 528 -> 520 KiB.

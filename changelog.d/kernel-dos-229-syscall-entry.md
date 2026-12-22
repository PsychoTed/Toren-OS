### DOS-229: checked arithmetic where system calls arrive

- The modules that take system call arguments (`syscall`, `user`, `sysinfo`, `launcher`, `terminal`,
  `input`) now deny clippy's `arithmetic_side_effects`, and CI runs clippy on the kernel
  (`make kernel-lint`). No reachable overflow was found; behaviour and ABI are unchanged.
- The key, event and terminal output queues share one checked ring index (`ring.rs`).
- The self-tests cover more system calls with an oversized count or length, and terminal output that
  wraps in the middle of a character.

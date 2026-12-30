### Fixed
- **Two self-tests no longer fail because the machine is busy:** `user_protect` and `map_new_smp` give up when nothing has moved for 20 seconds, not after 20 seconds in all, and end
  what they started. The case `ap-alloc-fail` logs every interrupt only until the kernel runs, since that log made its self-tests take twice as long (DOS-312, [#1167](https://github.com/PsychoTed/Toren-OS/issues/1167)).

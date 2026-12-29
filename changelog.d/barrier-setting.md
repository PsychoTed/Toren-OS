### The barrier between programs can be turned off

- `barrier = "off"` in `toren/boot.conf`, or `barrier=off` on the boot line, turns off the barrier that keeps one program from steering the processor's guesses in the next (IBPB, Spectre v2). It is on without a choice. On some older processors it takes much time at every change of program (DOS-209).
- `security` has a line for it, and `sys_info` kind 7 says whether the processor has it and whether it is used.

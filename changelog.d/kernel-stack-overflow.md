### Kernel: no stack overflow when the desktop starts a terminal
- Starting a desktop session could use up the 16 KiB stack of a kernel thread and stop the computer with a double fault (on main since PR #916, DOS-281). Three large frames lay on it at the same time; a system call now needs 8 KiB less at its deepest.
- `make iso` measures the deepest chain of calls in the kernel it ships and fails if it comes near the end of the stack. CI runs the desktop checks on changes to the kernel.

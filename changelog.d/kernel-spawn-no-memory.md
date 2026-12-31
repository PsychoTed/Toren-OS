### Kernel: memory that runs out when a program starts no longer stops the computer (DOS-347)

- Four allocations at the start of a program made the kernel stop when there was no memory for them. The start is now refused with `NO_MEMORY`, as everywhere else.
- Two new self-tests: memory runs out in each allocation of a start in turn (67 of them), with nothing left behind; and another thread changes the program's header while it is started, which gives a refusal or the whole program, never a mix (#652).

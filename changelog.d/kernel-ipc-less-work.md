### A system call asks for its program without the scheduler's lock

- Every system call took the lock that all processors share twice, only to see whether its program had ended, and most calls a few times more to find the
  program. Each processor now has a pointer to the program that it runs, which the scheduler sets at each switch.
- A copy of a few bytes to or from a program cleared and copied a list with room for 17 pages. With one page it has room for one.
- Counted in QEMU, a round trip between two programs takes 15,842 instructions instead of 17,040, and an empty call 338 instead of 406.
- The hardware test says how fast the processor ran, and on Intel processors that choose their speed by themselves it compares three
  preferences. It also says how late most ticks are, since the average counted self-tests that stop a processor on purpose (#643, #1384).

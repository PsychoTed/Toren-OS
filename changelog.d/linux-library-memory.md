### Linux library: the GS register, and memory for code that is made while running

- Linux programs can set and read the GS register (`arch_prctl`), where 64-bit Windows programs keep what belongs to a thread. On Toren the runtime still refuses it, which `docs/COMPATIBILITY.md` explains.
- A program can ask for memory that is both writable and executable. No page is ever both at once (W^X): the library switches between the two when the program writes or executes there. On Toren this waits for faults that reach the runtime.
- `/proc/self` and `/proc/<own number>/exe` are links as on Linux.

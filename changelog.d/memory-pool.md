### Programs share the machine's memory (ADR-0039, step 2)

- A program is no longer limited to 64 MiB. It can have all the memory that Toren's own reserve and the other programs leave. When there is no more, the program is told so (`NO_MEMORY`), and the desktop, the secure attention view and the terminal go on. The heap of Toren's own apps can grow to 256 MiB.
- `mem_map` and `mem_create` have no size limit of their own. Large calls work in steps, so that other programs run meanwhile (ABI 0.66).
- The compositor and the services map no more of a shared object than they have room for, however large the other program made it.

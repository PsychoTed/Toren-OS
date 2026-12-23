### Linux programs: GTK 4

- A small program with GTK 4, unchanged from Ubuntu, runs on Toren in QEMU: its window, text field, drop-down list and buttons. GTK draws with the processor there, since programs do not reach the graphics card. Large programs, such as GTK's own demonstration, still need more memory than the 64 MiB that a process may have. New test case `linux-gtk`.
- Linux programs can ask for all their user and group numbers (`getresuid`, `getresgid`).

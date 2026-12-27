### Linux: private mappings show what other programs change

- A private mapping of a file shows what other programs change in it through shared memory, until the program writes to the
  page itself, as on Linux (ADR-0061). Wine 11 needs it to open windows.
- The folder in `/tmp` where Wine's processes share memory is in memory and not on the disk (ADR-0054).
- With both, the unmodified Wine 11 that Flathub distributes opens Notepad in QEMU, and Notepad++'s 32-bit installer runs
  in it.

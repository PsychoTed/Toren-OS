### Linux: private mappings show what other programs change

- A private mapping of a file shows what other programs change in it through shared memory, until the program writes to the
  page itself, as on Linux (ADR-0061). Wine 11 needs it to open windows.
- The folder in `/tmp` where Wine's processes share memory is in memory and not on the disk (ADR-0054).
- With both, the unmodified Wine 11 that Flathub distributes opens Notepad in QEMU. Together with 32-bit code
  (ADR-0017, requirement 6), Notepad++'s installer runs in it too.

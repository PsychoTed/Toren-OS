### Linux: 32-bit code inside a 64-bit program

- A Linux program can switch to 32-bit code with a far jump, and ask for the one data segment that such code needs
  (`set_thread_area`). Wine runs 32-bit Windows programs that way, and the installers of many 64-bit programs are 32-bit. The
  installers of 7-Zip and Notepad++ go through in QEMU, and what they install starts.
- It is off for every thread that has not asked, for native programs, and for programs that have locked themselves in
  (ADR-0017). `thread_set_base` has a new `which`, and `thread_upcall` writes one word more (ABI `code-32-bit`).
- A new thread does not take over the segment of the one that made it, as it does on Linux: Wine asks for each thread.

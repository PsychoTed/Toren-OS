### Linux: programs reach each other's memory

- `process_vm_readv` and `process_vm_writev` work between programs of the same command or app. Programs that build on
  Chromium for Windows, such as Steam, need them: they prepare each process that shows web pages from another one, and
  Wine does that with these two calls.
- The program whose memory it is does it itself, between two of its own instructions, so no process of Toren gets at the
  memory of another, and nothing in the kernel is new. A program may ask for the memory of those that it has started, and
  of one that has named it with `PR_SET_PTRACER`, as on most Linux distributions. One that has locked itself in can only
  ask for those that it has started, and one that is not dumpable refuses all.

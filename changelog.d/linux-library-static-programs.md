### Linux personality: translation library

- New crate `linux/` (`toren-linux`, ADR-0042): loads a static Linux program and answers its system calls
  (memory, console input and output, time, signal state, limits). Nothing on Toren uses it yet.
- Its tests run real musl programs through the library on an ordinary Linux machine and compare the
  result with a native run.
- COMPATIBILITY.md has the milestones and an ordered list of what the kernel needs. First is floating
  point and SSE in user mode, which every x86-64 Linux program uses.

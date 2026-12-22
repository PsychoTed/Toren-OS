### Linux programs: libraries, and code made while they run

- Dynamically linked Linux programs run on Toren: `ld.so` loads the C library and others from `/linux`. A program with one thread can put another in its place (`execve`), and programs can make code themselves.
- `mem_protect` can make a program's own pages readable and executable (ABI 0.56, ADR-0047). It takes the new `new-code` capability, which the shell gives only to the runtime of a Linux program. No page can be written on one CPU while it is code on another. Nothing changes for native programs: all their code comes from their file.
- The kernel looks up each page once instead of three times when it copies to or from a program.
- Tests: `user_code` changes the same page between data and code 1000 times with two threads on it, and the QEMU case `linux-programs` runs a program that is linked with glibc. A test script that hangs now fails its own case instead of stopping the whole run.

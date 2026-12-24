### Linux programs: `make` and FFmpeg work

- About thirty more system calls for Linux programs, about users, capabilities, priorities, locked memory and processor time, and `waitid`, `preadv` and `pwritev`. Without them `make` could not start any command. `make` with GCC, and FFmpeg, now give the same results as on Linux in the library's tests on a Linux machine. What Toren does not have is answered as such (`docs/COMPATIBILITY.md`, "Users, priorities and locked memory"). No kernel change.

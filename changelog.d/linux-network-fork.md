### Linux programs: network

- An open network connection follows into the process that a Linux program makes with `fork`, and into the program that it starts. Up to 15 at a time (docs/COMPATIBILITY.md). It could only be closed there before.
- `net-service` gives each process that shares a socket a capability of its own (`SHARE`), so that nothing stays behind when one of them is killed.

### Linux programs as servers

- **`linux --listen <program>`** lets others connect to a Linux program over TCP, for example a web server. Without it nobody can, as before (ADR-0053). A program that wants to be reached only from this machine (127.0.0.1) is refused, not opened to others.
- The network service has `LISTEN` and `ACCEPT`. At most 16 connections wait to be accepted, and the numbers that protect a connection from strangers come from the kernel's random numbers.

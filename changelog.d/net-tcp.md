### Network

- Programs with the network capability can open TCP connections (ADR-0053). A connection is a capability, and it ends with its last holder. 64 connections in all, 32 for each program.
- New shell command `fetch <address of a page>`: shows a web page as it is sent. Only `http` so far.
- `net-service` maps memory for connections when they are opened: up to 14 MiB, none before.

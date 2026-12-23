### Network

- Programs with the network capability can send and receive UDP datagrams (ADR-0053). A socket hears only the machines and ports that it has sent to. TCP and UDP sockets share the limits: 64 in all, 32 for each program.
- New shell command `udp <address or name>:<port> <text>`: sends a text in one datagram and shows the answers.

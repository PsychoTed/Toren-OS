### Linux programs can use sockets that keep messages apart

- `SOCK_SEQPACKET` works between Linux programs, in pairs and by name, and `SOCK_DGRAM` in pairs. Browsers talk between their own processes this way. One message is at most 64 KiB, and datagrams to a name, as for `syslog`, are still missing (`docs/COMPATIBILITY.md`). No kernel change.

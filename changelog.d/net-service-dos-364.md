### Network: a film over HTTP/3 loses fewer datagrams (DOS-364)

- A UDP socket kept 64 KiB for its program, which a film at 40 Mbit/s fills in 13 ms. A socket that needs more now gets 512 KiB: eight sockets at the same time, and four of one program.

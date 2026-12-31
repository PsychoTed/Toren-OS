### Linux programs ask less about sockets that they write to

- Whether a pipe or a socket between programs has room is now kept in the program after the first question, as long as no other process writes there. Before, each `poll` and `epoll_wait` asked about it again: in Firefox's main process 97 % of the questions of this kind. A page with 100 pictures loads 12 % faster (1.90 s before, 1.67 s with it; QEMU with two processors, two starts each).
- `recvmsg` does not ask on its own any more whether the socket names who writes: the answer to the read says so.

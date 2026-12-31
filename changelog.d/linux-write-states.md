### Linux programs ask less about sockets that they write to

- Whether a pipe or a socket between programs has room is now kept in the program after the first question, as long as no other process writes there. Before, each `poll` and `epoll_wait` asked about it again. In Firefox's main process these were 97 % of the questions of this kind.
- `recvmsg` does not ask on its own any more whether the socket names who writes: the answer to the read says so.

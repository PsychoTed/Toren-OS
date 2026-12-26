### Linux: a call that waits keeps its file

- A thread that waits in `read`, `accept`, `epoll_wait` and the like keeps its file or socket when another thread closes the
  descriptor. Before, it got an error, or data of another file that had the number by then.
- `/proc` says of a program's own threads whether they sleep.

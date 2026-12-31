### Linux: calls that do not wait are not interrupted

- Linux programs: a call that does not wait (a socket or pipe with `O_NONBLOCK`, `MSG_DONTWAIT`, `epoll_wait` with the time 0) is no longer answered with "interrupted" when a signal comes at the same time. Programs took that for a broken connection: the X server Xwayland, which has a timer of 5 ms, now and then closed a new connection at once.
- Linux programs: calls on sockets begin again after a signal handler with `SA_RESTART`, as on Linux.
- Linux programs: `poll` on an epoll, as `xwayland-satellite` does, no longer keeps a processor busy for ever once a file in that epoll has changed without having anything to report.

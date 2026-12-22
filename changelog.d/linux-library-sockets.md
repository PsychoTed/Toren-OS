### Linux personality: local sockets and `epoll`

- The library in `linux/` answers `socketpair` and the calls that send and receive, `eventfd`, `select` and
  `epoll`. Python's `asyncio` gives the same answers as on Linux. Sockets with a name or an address come later.

### Linux personality: programs that connect to each other

- The library in `linux/` answers `socket`, `bind`, `listen`, `accept` and `connect` for sockets with a path or an
  abstract name (`AF_UNIX`, streams). Python's `socketserver`, `asyncio` and `multiprocessing.connection` serve
  clients in other programs with the same answers as on Linux.

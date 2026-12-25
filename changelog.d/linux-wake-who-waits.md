### Linux programs: only those that wait for something are woken by it

- When several Linux programs ran together, everything that one of them did with a pipe, a socket or a lock woke all the
  others, which then asked the shared service again about everything that they waited for. The service now remembers what
  it has told each process, and wakes a process only when one of those answers is different. In Chromium, processes that
  had nothing to do were woken about 300 times a second before, and almost never now.
- `epoll_wait`, `poll` and `select` ask the service one question about all their descriptors instead of one or two for
  each.

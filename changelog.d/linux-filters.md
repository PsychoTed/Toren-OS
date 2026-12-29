### Linux: programs that lock themselves in with a filter

- Firefox turned its whole sandbox off on Toren, because the Linux library had no filters for system calls (`seccomp`), so web
  pages ran with the browser's files and network (DOS-306). Now it is on, and `about:support` says yes to every line.
- A filter by itself protects nothing, since it runs in the program's own process. So Toren accepts a program's first filter only if
  it gives up all files, and then really takes the capabilities for files, input, terminal and other programs away, and the network if
  the filter has none. Nothing gives them back. Any other first filter is refused (ADR-0063, amendment).
- That also works for a program with several threads. `unshare` knows `CLONE_NEWPID` and `clone` knows `CLONE_NEWIPC`.
- Chromium's web pages have the same filters on top of their lock. Its processes for graphics, sound and printing are not locked
  in, as before: they need files, and Toren does not say yes to a lock that is not there.

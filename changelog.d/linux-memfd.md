### Linux programs: files in memory

- Linux programs can make files that are only memory (`memfd_create`), map them together, pass them on and seal them. Graphical programs share their pictures with the window server that way. Nothing of it reaches the disk (ADR-0054).
- Shared memory without a file stays shared after `fork`. It was a copy before.
- `fallocate` makes a file longer if there is room for that on the disk.

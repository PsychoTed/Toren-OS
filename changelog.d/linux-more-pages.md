### Linux programs get more of their files with one question

- **A program that touches a part of a mapped file gets up to three more parts of 64 KiB with it,** if `tfs-server` has them in memory (ADR-0066). Firefox's main thread asked for 1,800 such parts, one at a time, each time it started.

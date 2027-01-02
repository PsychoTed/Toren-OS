### Linux programs get more of their files with one question

- **A program that touches a part of a mapped file gets up to three more parts of 64 KiB with it,** if `tfs-server` has them in memory (ADR-0066). Firefox's main thread asked for 1,800 such parts, one at a time, each time it started. Now it is about 980, and a start with the files in memory is 0.2 to 0.35 s shorter on a ThinkPad from 2013 (means of four, which vary by more than that). The first start takes as long as before.

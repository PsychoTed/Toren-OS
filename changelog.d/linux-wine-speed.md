### Linux programs ask each other's service less, and Wine is faster

- A program that waits for many things, as Wine's server does with `epoll`, asked about all of them again after every change. The answers now say what has changed, and only that is asked about again. The state of a pipe that a program waits for comes with the answer that changed it. One small Windows program makes 25,000 round trips instead of 51,000.
- A path is looked up in the file service with one question instead of one for each folder (`TREE_WALK`).
- Programs with one thread also share the file pages of mappings that they may write to, until they write, and short mappings share pages like long ones (ADR-0066).
- Wine in QEMU without hardware support, one processor: a small Windows program takes 10 to 11 s instead of 14, and the first one 55 to 59 s instead of 73. The same Wine on Linux in the same QEMU takes 1.4 and 6.6 s. Not measured on real hardware.

### Linux programs: less work for each question to the service that they share

- What a program can read from a pipe that only it reads, and does not write to, comes with the answer that says that there is something, up to 1 KiB. One small Windows program makes 18,900 round trips instead of 25,000.
- Each system call looked through 64 signals several times, each request cleared three buffers of 4 KiB, each small block of memory was searched for in a list, and a wait compared everything that it waits for with many other things. None of that happens any more.
- Wine in QEMU without hardware support, one processor, before and after side by side: a small Windows program takes 7.6 s instead of 9.4, and the first one 59 s instead of 72. It is 20 % fewer instructions for each program. Not measured on real hardware.
- Whether a program may wait for an empty pipe was asked each time. Now it is told when that changes. A server that waits for more than 64 things forgot all that it knew of them before each wait, and asked again. Both show with a Windows program that has a window.

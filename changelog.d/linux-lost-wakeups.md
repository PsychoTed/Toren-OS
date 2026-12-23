### Linux programs: no more waiting for something that already happened

- A program in `accept`, or in `read` or `write` of an `eventfd`, could sleep forever when another program
  connected or changed the value at just the wrong moment. The library looked first, and read the count
  of changes afterwards, so that it waited for the change after the one it had missed. Now it looks at
  the state that comes with the count.
- When a `fork` was taken back, the file locks of the child and of the programs in its process stayed until the end of the `linux` command.
- Starting a thread could fail on a busy computer when many others had just ended. The kernel counts a thread until it is gone, and the runtime waited at most 0.1 seconds for that. Now it asks the kernel whether the thread is gone.
- A program that was still running when the `linux` command ended could print "the service for Linux programs is gone". Only the first program says that now, because then something is wrong.

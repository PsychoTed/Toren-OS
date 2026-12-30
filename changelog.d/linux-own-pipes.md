### Linux: threads of a program wake each other faster

- A pipe or a pair of sockets that a program uses between its own threads is in its own memory once it is used much
  (ADR-0069). Before, every byte went to the programs' service and back, and all other threads of the program waited
  meanwhile. There and back between two threads takes 0.3 ms instead of 1.4 ms in QEMU. Browsers do this a lot.
- A pipe between two programs that has to leave such memory, as when an open file is sent through it, is back there soon if it was used much.
- `linux-speed` measures it.

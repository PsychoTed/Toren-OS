### Linux programs with many threads are faster

- After every system call the library asked the service that the programs share about each thing that the other threads wait
  for, one at a time, although nothing had changed. Now it remembers the answers until something changes, and asks about
  everything at once.

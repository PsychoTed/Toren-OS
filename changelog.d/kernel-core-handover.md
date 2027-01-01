### A core changes hands at once for a program that mostly waits

- With the protection that keeps web pages on a core of their own (`threads=guard`, ADR-0075), a program that only had a little to do could
  wait up to 8 ms until the page's core let it in, each time. On a computer with two cores that held up the page itself, which waits for the
  answers of others. Now a thread that has used little of the processor lately asks for the core at once. What may run beside
  what is as before.

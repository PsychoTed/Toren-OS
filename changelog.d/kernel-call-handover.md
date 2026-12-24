### Programs that ask each other need fewer interrupts

- When a program asks another one something and sleeps until the answer comes, the other program now runs on the same core
  at once. Before, the kernel woke another core for it each time. No change of the ABI.

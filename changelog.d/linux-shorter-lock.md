### Linux apps with many threads spend less time in Toren

- Each system call from another thread than the last one moved several kilobytes of what Toren keeps about the threads, and then looked up every thread that sleeps, one by one. Other threads of the program wait meanwhile. In a test with 60 threads a call now takes 69 ns instead of 645, and with what follows it 0.6 µs instead of 2.0.

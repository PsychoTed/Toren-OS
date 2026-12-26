### Linux: the escape test looks at everything that a locked-in program holds

- The hostile program in `linux-confine` missed handles in table entries that had been used more than 64 times, and so the door to its files that a locked-in program has. It also kept what it had asked for by hand before the lock. Now it closes that, sees every handle, and says which files it reaches after the lock: the one that it may read and its own program, and no others. The check that nothing is hidden in the table had never run, since the program ended before it.

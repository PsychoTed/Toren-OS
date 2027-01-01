### Wine's server wakes the threads of Windows programs through shared memory

- A pipe moves to memory that two Linux programs share when only they use it (ADR-0069). That left out pipes of which the reader had kept the other end too, as each thread of a Windows program does. They get the memory now, and go back to it sooner when something ended it.

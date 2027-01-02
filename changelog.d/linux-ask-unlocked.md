### Threads of a Linux program go on while another one asks what is new

- **After a call, a thread tells the service for Linux programs what it did and hears what is new without the program's lock.** Until now all other threads that needed the system waited for that answer. While Firefox loads its first page, its main thread waits for this lock about half of the time.
- The order of the questions is the same, and a thread still goes on only when the service has heard what it did (ADR-0080).

### Linux programs: one that takes much shared memory no longer stops all others

- The service that the programs of one `linux` command share went silent when they had about 115 pieces of shared memory, and all of them waited for ever. Chromium did that. Now the program that wants too much gets the error `ENOMEM`, no program can take everything from the others, and the service goes on (#911, DOS-275).

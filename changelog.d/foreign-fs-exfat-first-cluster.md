### Review finding DOS-276: exFAT numbers from a prepared stick

- An exFAT file or directory whose first cluster is not on the volume is now reported as damaged. Before, the `foreign` command that opened it stopped with a crash (DOS-276). A program that writes to such a stick could also stop halfway and leave the stick marked for a check.
- A new test puts wrong numbers with correct checksums into exFAT directories, then reads and changes everything there.

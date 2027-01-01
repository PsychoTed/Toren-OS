### Installer: the system is a file beside it (DOS-338)

- The installer carried the whole system and was at 108 of the 128 MiB that a program may have. It now reads the system from the boot file
  `system.image`, where the boot loader put it, and is 3 MiB itself. Installing and updating from a stick take about 100 MB less memory.
- It checks the system's length and SHA-256 before it writes anything. A stick that is damaged or read wrongly is refused.
- An update whose system is too large for a disk that an earlier update left unfinished says how to finish that one, which keeps the files.

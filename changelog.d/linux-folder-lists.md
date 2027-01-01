### Lists of large folders are made once

- The file service read and sorted the whole folder again for each part of a long list, which a Linux program gets 4 KiB at a time. Now it keeps the last lists until something in those folders changes, for all programs.
- The Linux library keeps the lists that it got, as it keeps other answers about files (ADR-0079). Wine lists the same folders again and again to find names without regard to upper and lower case.

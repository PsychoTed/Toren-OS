### Hardware test: longer log file names

- `fsread putlog` accepts log names up to 128 characters (was 64). The X570 AORUS ELITE's name (`gigabyte-technology-co-l-x570-aorus-elite-<hash>-<date>-<time>.txt`, 71 characters) was refused, so its log was never saved (DOS-215).
- A refused `putlog` now says why instead of printing the shell usage.

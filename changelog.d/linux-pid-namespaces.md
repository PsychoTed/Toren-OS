### Linux programs: numbers of their own (ADR-0063, step 3 of 6, second part)

- `clone` with `CLONE_NEWPID` gives a program its own namespace for the numbers of programs. It is number 1 there, and it and its children cannot send signals to programs outside, or ask about their groups and sessions. Chromium's sandbox puts each page in one.
- The first program gets the orphans of its namespace, and all others there end with it, as on Linux.

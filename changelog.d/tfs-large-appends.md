### Files: large appends of Linux programs lose nothing (DOS-354, DOS-356)

- If the disk got full in the middle of one of 16 KiB or more, the program was told of too little, and wrote some of it again.
- If another program appended to the same file in the middle of it, what that one wrote was overwritten.

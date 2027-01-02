### Files are found with fewer reads from the disk

- **`tfs-server` keeps more of the file tree in memory, depending on how much memory the computer has:** up to 32 MiB instead of 4. It takes it only when it is needed.
- **What it has just written it need not read again.** Every save writes a new way from the root of the tree to what has changed.
- On a ThinkPad from 2013, Firefox's third start read the disk 329 times instead of 1,022 up to its window, which comes 0.3 to 0.4 s sooner when Firefox has run before. The first start takes as long as before.

### Files are found with fewer reads from the disk

- **`tfs-server` keeps more of the file tree in memory, depending on how much memory the computer has:** up to 32 MiB instead of 4. It takes it only when it is needed.
- **What it has just written it need not read again.** Every save writes a new way from the root of the tree to what has changed.

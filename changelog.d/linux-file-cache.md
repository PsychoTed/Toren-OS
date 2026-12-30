### Programs that start again read much less from the disk

- The file service keeps what Linux and Windows programs have just read, not only what they map. Wine reads its libraries once more for each of its processes, and each time they came from the disk.
- It also keeps more of the disk's directory in memory (4 MiB instead of 512 KiB) when Toren runs from a disk.

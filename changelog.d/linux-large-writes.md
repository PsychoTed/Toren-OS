### Linux programs write large pieces to files in one go

- A write of 16 KiB or more from a Linux program reaches the file service in memory that both see (`TREE_WRITE_SHARED`), up to
  128 KiB at a time, instead of 4 KiB in each message. The file service then writes whole pieces of the file, instead of the
  same piece four times. A program that has locked itself in still writes with messages.

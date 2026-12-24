### Linux programs start directly from the disk

- `linux /linux/...` starts scripts by their `#!` line and programs through symbolic links, as on Linux.
- The program can be as large as the disk has room for. Before, the shell first read the whole file into memory, which
  failed for the largest programs, such as browsers. Now only the parts that the program uses are read.

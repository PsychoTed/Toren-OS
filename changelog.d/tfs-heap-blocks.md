### The file server finds memory without a search

* The heap of `tfs-server` keeps freed small blocks by size, as the Linux library's does. Each request makes and drops
  many of them, and searching the heap for each took about 30 % of the program's own time while Steam started.

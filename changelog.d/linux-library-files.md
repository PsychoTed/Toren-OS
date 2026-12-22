### Linux personality: files and folders

- The library in `linux/` answers the file system calls of a Linux program: paths with symbolic links,
  descriptors, folders, links, permissions, times and private file mappings.
- Its tests run about 75 BusyBox commands (`ls`, `cp`, `tar`, `sed`, `gzip` and others) through the library
  and natively, and compare the output and the files afterwards.
- COMPATIBILITY.md lists what TFS misses for Linux programs: symbolic links, permission bits and setting
  the changed time.

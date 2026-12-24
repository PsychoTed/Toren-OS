### Files are found faster

- The file system no longer unpacks a whole tree node for each question about a file when the node is in memory and already
  checked. It searches the node and unpacks only the entry that was asked for. A name is found about twelve times
  faster in the file service (18 to 1.5 µs on the build machine). The disk format is the same.

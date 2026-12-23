### TFS remembers the parts of the file tree that it has read

- `tfs-server` keeps 128 checked tree nodes in memory (512 KiB) instead of reading them from the disk for each lookup. In QEMU with a virtio disk a lookup takes 0.5 ms instead of 11, and a file is read about four times as fast. What is on the disk does not change, and a scrub still reads all of it.

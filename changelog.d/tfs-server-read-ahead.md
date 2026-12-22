### Files: reading in order reads each chunk once

- `tfs-server` keeps the 16 KiB chunk it read last until something may change a file. TFS reads and checks a chunk whole, and a request carries at most 4 KiB of it, so reading a file in order used to read, check and decrypt every chunk about five times: 1603 blocks from the disk for a 512 KiB file, now 323. This covers `cat` and Linux programs. Programs that read through a granted file object gain little, because each of their requests still drops the chunk.

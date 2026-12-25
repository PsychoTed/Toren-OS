### tfs-server: files are read in larger pieces

- When reads of the disk follow each other, `tfs-server` asks for 64 KiB at once instead of 16 KiB, and answers the next reads from memory. If that was used, the next read elsewhere asks for as much too; if not, only for what is wanted. No change to the disk format or to the drivers.
- Chromium's start in QEMU without hardware support, one run each: 53,000 requests to the disk instead of 92,000, 20 s of waiting for it instead of 30, and the page shows after 64 s instead of 70. The disk there is a program that keeps it in memory. Not measured on a real disk.

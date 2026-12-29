### TFS: apps install with far fewer writes to the disk

- The file service and the installer put writes that lie side by side into one request of up to 64 KiB, and save up to 4 MiB at a
  time instead of 1 (still at least once a second). An app with many small files now takes 26 requests and 1.2 flushes for each MiB instead of 277 and 4.7.
  This matters most on a USB stick, where each request is a command of its own. Not measured on real hardware yet.

### GUI: apps take the memory they use (GUI-179, #1036)

- An app started with 16 MiB of heap, of which most apps use 1 to 4. It now starts with 1 MiB and takes more when it needs it, up to 256 MiB as before. In QEMU the desktop with one window open went from 87 to 57 MB, since the file dialog's service had the same heap.

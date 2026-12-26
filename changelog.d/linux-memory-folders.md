### Linux: `/run` and `/dev/shm`

- Linux programs have `/run` and `/dev/shm`, which are only memory: what programs put there never reaches the disk and is
  gone when they end. `shm_open`, `shm_unlink` and `sem_open` of the C library work, so programs can share memory by name.
- A new Linux process has the name of the one that made it from the start. For a moment `ps` could show it without one.
- `name_to_handle_at` answers that files have no handles. Wine's background programs ask through libudev, sometimes.

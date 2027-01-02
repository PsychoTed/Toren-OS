### Files answer while the disk saves

- Toren saves what Linux programs changed after at most a second. Until the disk had flushed it, which takes about 45 ms on an
  older SSD, every question about a file had to wait. Now the disk does that while others get their answers. Programs that ask for
  their data to be on the disk (`fsync`) still wait until it is.

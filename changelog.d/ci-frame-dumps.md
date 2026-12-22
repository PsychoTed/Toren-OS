### CI: QEMU frame dumps in memory

- The GUI and app checks write QEMU's frame dumps to `/dev/shm`. One check failed because QEMU did not answer a frame dump within 3 seconds, right after the ISO was built. Load on the processor did not reproduce it, so a busy disk is the likely cause.

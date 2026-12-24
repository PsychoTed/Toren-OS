### A program can share more memory

- A process can map 1024 memory objects instead of 128 (ABI 0.71; no new system call), and its mappings no longer count among
  its 255 capabilities. Chromium maps about 180 and ended itself at the old limit.
- Programs cannot use up the kernel's places for capabilities: the last quarter is only for Toren's own services.
- The kernel does not keep interrupts off longer because of this. To unmap many small objects takes more and shorter
  steps instead.

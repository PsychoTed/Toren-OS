### Kernel: a program can have 1023 capabilities instead of 255 (ABI 0.77)

- The capability table of a process starts as before and grows when it is full. Chromium needs that: each piece of memory that Linux programs share costs their common service two capabilities, and Chromium has more than 115 pieces (DOS-275). Toren's own services still have a quarter of all places in reserve, whatever programs do.

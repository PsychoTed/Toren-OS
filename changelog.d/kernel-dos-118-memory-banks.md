### Large holes between memory banks cost no memory

- The kernel keeps one byte for each page of memory. It had bytes for the holes in the address space as well, up to the highest
  page. A computer with memory at 1 TiB, as servers and some AMD boards have, lost 256 MiB to a hole, and the start looked
  through all of it (DOS-118, #215). Now only the stretches that hold memory have bytes. An ordinary PC with a 2 GiB hole below 4 GiB
  saves 512 KiB.

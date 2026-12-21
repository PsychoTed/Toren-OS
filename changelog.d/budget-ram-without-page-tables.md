### Tests: idle RAM budget without page tables (#592, DOS-224)
- `ram_used_kib` varied 1360-1372 KiB on the same kernel, so main failed its 1370 KiB limit about
  one run in ten. All of the variation is page tables: the kernel's random heap and stack placement
  needs 0-3 more of them, and the boot modules' layout in the direct map moves the rest.
- The hard limit is now on `ram_kernel_kib` (idle RAM without page tables, 1232 KiB on every run;
  limit 1242 = the old 1370 minus 32 page tables). Page tables get their own ceiling,
  `page_tables_kib` 192 KiB, to catch a leak. `ram_used_kib` is still measured.

### Memory on demand

- `mem_map` has a new flag, bit 2 (ABI 0.53): the kernel zeroes and maps each page when it is first touched, by the program or by the kernel for it. The pages count at once and are promised, so a touch never fails for lack of memory. Without the flag nothing changes.
- Linux programs use it for all their memory. In QEMU a thread with the usual 2 MiB stack starts and ends in 0.66 ms instead of 2.5, and holds only the memory that it touches. Filling new memory takes as long as before.
- `mem` counts promised memory as used, and `sys_info` kind 1 tells how much it is.
- The kernel grew by the page fault path and three self-tests (`on_demand`, `on_demand_smp`, `user_demand`).

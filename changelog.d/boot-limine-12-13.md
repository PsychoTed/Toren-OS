### Limine 12.13.0 on every image

- All images now start with the same Limine, 12.13.0, fixed by its SHA-256. Until now images without a Secure Boot key
  took whatever was newest in the 11.x branch (11.4.1), and those with a key 12.12.0.
- **Keyboards in the start menu:** this version reads keys from both of the firmware's input protocols, and from keyboards
  that the firmware leaves detached from its console. A Surface Pro 2 sometimes had a dead keyboard in the menu. Whether
  this was the cause is not proven: the fault is rare and has to stay away on the computer itself.
- The memory's direct map stays at the address that it has always had (`randomise_hhdm_base: no`). This version would place it at random, and then the kernel
  does not reach devices above 4 GiB in every second boot (DOS-371, #1351).
- **Raspberry Pi 5:** the fault that `tools/limine-el2-mmu-off.patch` worked around is fixed in this version, so the patch is
  gone. Tried in QEMU with 8 GB, where 11.4.1 stops, and not on a Pi.

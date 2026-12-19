### Hardware test ISO

- New `make iso-hwtest` (build/toren-x86_64-hwtest.iso, docs/HWTEST.md): boots the self-test
  kernel with `test=hwtest` on real PCs. Runs the self-test case, the stress test, the USB and disk
  drivers and `hwinfo`/`lsblk`/`security`/`irq`, then shows a PASS/FAIL summary with a machine
  name and drops to the shell.
- Machine name from SMBIOS (Limine SMBIOS request, `kernel/src/smbios.rs`, self-test kernel only):
  maker, model and a BLAKE2s hash of the serial numbers and UUID, which are never shown.
  New self-test `smbios_parse` (74 self-tests).
- Disk drivers (AHCI, NVMe, virtio-blk) take a new argument `readonly`: the shared disk service
  reports the disk read-only and refuses every write. The hardware test boot uses it.

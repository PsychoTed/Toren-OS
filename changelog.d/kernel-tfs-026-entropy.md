### Kernel random generator (TFS-026)

- New `kernel/src/entropy.rs`: BLAKE2s-256 (RFC 7693) hashes RDSEED output (RDRAND on CPUs without
  RDSEED) and 1024 cycle-counter jitter samples into a seed, then a fast-key-erasure ChaCha20
  generator (RFC 8439 block function) makes the output, reseeded with a fresh hardware value and the
  cycle counter on every request. Same shape as Linux's generator since 5.18. Seeded at boot.
- New syscall 36 `random_fill(buf, len)` (ABI 0.25, at most 256 bytes): returns 1 if a hardware
  source seeded the generator, 0 for jitter only (no key material then). `libtoren::random_fill`.
- `tfs-server` and the installer take the pool and volume UUIDs and the directory-hash salt from it
  instead of RDRAND mixed with the clock (TFS-026), and warn when only jitter is available.
- Self-test `entropy` (count 71): BLAKE2s and ChaCha20 test vectors and fresh output, also on a
  CPU without RDRAND (`selftest-bios-qemu64`).
- Size: the release kernel grows from 540 to 548 KiB (+5.8 KiB `.text`), above the 512 KiB soft
  budget like the base, under the 640 KiB hard budget.

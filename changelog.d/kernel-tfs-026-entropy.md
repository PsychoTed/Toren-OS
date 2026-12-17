### Kernel random generator (TFS-026)

- New `kernel/src/entropy.rs`: BLAKE2s-256 hashes RDSEED output (RDRAND on CPUs without RDSEED)
  and 1024 cycle-counter jitter samples into a seed, then a fast-key-erasure ChaCha20 generator
  makes the output, reseeded with a fresh hardware value and the cycle counter on every request.
  Same shape as Linux's generator since 5.18. Seeded at boot. The primitives are the RustCrypto
  crates `blake2` 0.11.0 and `chacha20` 0.10.2 (pinned, `zeroize` on), the kernel's first crypto
  dependencies. `kernel/.cargo/config.toml` forces chacha20's software backend (`--cfg
  chacha20_backend="soft"`): the kernel saves no SIMD state, so AVX2/SSE2/NEON must never run;
  `entropy.rs` refuses to build without the flag, and the release kernel has no xmm/ymm/zmm
  instruction.
- New syscall 36 `random_fill(buf, len)` (ABI 0.25, at most 256 bytes): returns 1 if a hardware
  source seeded the generator, 0 for jitter only (no key material then). `libtoren::random_fill`.
- `tfs-server` and the installer take the pool and volume UUIDs and the directory-hash salt from it
  instead of RDRAND mixed with the clock (TFS-026), and warn when only jitter is available.
- Self-test `entropy` (count 71): BLAKE2s and ChaCha20 test vectors and fresh output, also on a
  CPU without RDRAND (`selftest-bios-qemu64`).
- Size: the release kernel grows from 540 to 556 KiB (+14.5 KiB `.text`, +1.2 KiB `.rodata`; a
  hand-written version was 548 KiB, chosen against for review status), above the 512 KiB soft
  budget like the base, under the 640 KiB hard budget.

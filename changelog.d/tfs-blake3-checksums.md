### TFS: BLAKE3 block checksums (format v0.11)
- New tree and data blocks are checksummed with BLAKE3 (`cksum_alg` 2) instead of SHA-384: all 256 bits for unencrypted blocks (in `cksum` and the unused `tag` field, no extra bytes), 128 bits for encrypted ones, whose AEAD tag authenticates them. SHA-384 was the write bottleneck (John, 2026-12-11); pointers with SHA-384 stay readable. Label and superblock keep full SHA-384.
- Measured per core (x86, AES-NI): sealing + checksum 1.2 GB/s for 4 KiB and 1.8 GB/s for 128 KiB blocks, up from 0.34-0.37 GB/s.
- A copy whose checksum is right but whose tag is not counts as bad: the other copy is tried and the bad one repaired; only when no copy is whole does an authentication failure stop the mount.
- TFS.md records two requirements: the block path must scale across cores before kernel integration (Gen5 NVMe, about 14 GB/s), and key slots use no RSA/ECC (ML-KEM for any asymmetric wrapping, Argon2id for passwords).

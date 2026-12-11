### TFS: block encryption (format v0.10)
- Every node and data block of an encrypted pool is sealed with AES-256-GCM-SIV (John's choice, 2026-12-11) under a per-commit subkey (HKDF-SHA-384 over a fresh 192-bit salt), with the nonce a counter in RAM; the salt is never taken from the disk, so restored images and rolled-back snapshots never reuse a nonce.
- `Tree::create_encrypted` / `open_encrypted` with a `KeyRing` (pool key plus per-owner keys, unique generations) and a caller-supplied `Entropy`; a failing entropy source fails the commit before anything is written.
- Format v0.10: `enc_alg` 1, feature `INCOMPAT_ENCRYPTION` set from the first transaction (`Pool::create_with`), `key_gen` never 0 when encrypted, associated data defined in TFS_FORMAT.md "Encryption".
- A block whose checksum is right but whose tag is not (wrong key, forgery) stops the mount instead of rewinding; unencrypted or downgraded transactions are never used by a reader with keys.
- Measured: GCM-SIV 1.9-2.8 GiB/s sealing on x86 with AES-NI, on par with GCM; SHA-384 checksums (~490 MiB/s) set the write speed.
- Key slots and master key come in the next step.

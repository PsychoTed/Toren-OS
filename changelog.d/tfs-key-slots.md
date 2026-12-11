### TFS: key slots, master key and key table (format v0.13)
- New key area in the two key slot regions: up to 8 slots, each wrapping a random 256-bit master key with AES-256-GCM-SIV. Slot kinds: the recovery key (always at least one), key files, and passwords through Argon2id (default 1 GiB, 3 passes, 4 lanes; floor 64 MiB, 3 passes).
- The master key seals a key table with a random key per generation for the pool tree and each owner, so every key is available before the first tree block is read.
- `Tree::create_sealed` / `open_sealed` (a wrong secret fails before any tree block is read), `add_slot`, `remove_slot`, `new_key_gen`. A pool with a key area is locked even if its superblocks claim it is unencrypted.
- Password policy (John, 2026-12-11): the user chooses; the default is a strong passphrase, a weaker one only after a clear warning. Protection of a stolen disk equals the weakest slot kept; old copies of the area still open with removed secrets (documented in TFS.md).

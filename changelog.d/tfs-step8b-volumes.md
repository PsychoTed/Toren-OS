### TFS: volumes (step 8b, format v0.7)
- **Format v0.7:** the pool's tree holds a volume table: pool super entry `TFS-VOLS` at
  `(0, 0, 0)`, a record per volume at `(vol, 1, 0)` (name, UUID, name policy, secret 32-byte
  name-hash salt) and the volume's file system in the subtree `(vol, 2, 0)`. Directory hashes
  are SHA-384 over the volume's salt followed by the name, so collisions cannot be searched for
  without the salt (John's decision). Byte 10 of the file system super entry is reserved again.
  Described in TFS_FORMAT.md "Volumes".
- `Fs::create` creates a pool without volumes; `create_volume`, `remove_volume`, `volumes`,
  `volume_by_name` and `volume_tree`. Every file and directory operation takes a `VolId`.
  Volume numbers and object numbers are never reused; removing a volume frees all its blocks.
- Tests in `tests/volumes.rs` (model with a leak check, isolation, salt, byte layout, forged
  records, power loss at every call); the file and directory tests and fuzz targets run in a
  volume.
- The file write-amplification budget is raised to 1 050 / 31 400 / 5 000 (John's decision):
  every commit also rewrites the pool tree's leaf that points to the volume, 8 KiB per
  transaction. Removing that cost is open as TFS-013.

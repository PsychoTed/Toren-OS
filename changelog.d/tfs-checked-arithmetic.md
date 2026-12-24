### Fixed: a volume with an impossible space count could stop the storage server (TFS-027)

- A volume record on the disk can say that the volume uses almost 2^64 blocks. If the volume also had a
  reservation and changes waiting, a write to another volume made the count overflow and stopped the
  storage server. The write now gets an error. A disk only has such a record if someone made it on
  purpose, since ordinary damage fails the checksum.
- CI now refuses arithmetic in the TFS library that can overflow without a check (#640). `tree.rs` and
  `cache.rs` are not included yet.

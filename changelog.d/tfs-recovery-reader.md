### tfs-recovery: standalone recovery reader (step 1)
- New host tool `tfs-recovery/` for Linux, Windows and macOS: finds the Toren TFS partition in a
  disk's GPT (512- or 4096-byte sectors) or a bare pool image, unlocks an encrypted pool with the
  24-word recovery key or a password, and shows `info` (location, key slots, volumes) and `ls`.
- Strictly read-only: the disk is opened without write access and the TFS device refuses every
  write, flush and discard, so mount-time repairs of damaged node copies are counted, not made.
- Shares the GPT parser with the block service (`user/gpt.rs`); new CI workflow tests it on all
  three systems.

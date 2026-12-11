### TFS: volumes with encryption off (format v0.12)
- `KeyRing::assign_plain(owner)`: that owner's subtrees are written unencrypted inside an encrypted pool (John, 2026-12-11). The file system will never allow it for the system volume.
- Read rule: every child node and data block is encrypted exactly when its parent is; only a subtree root in an encrypted leaf follows its owner's choice. A plain volume can therefore never point at another volume's sealed blocks.
- No confidentiality for such a volume, but integrity remains: its blocks hang off the authenticated pool tree by full 256-bit BLAKE3 checksums, so an offline change is found as damage.

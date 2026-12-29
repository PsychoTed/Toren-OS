### TFS: superblocks of newer versions are not taken for damaged ones (TFS-030)
- **The end of a superblock is ignored when a feature bit says that it is in use.** Before, any byte there made the
  superblock count as damaged, whatever its feature bits said. So this version of Toren would have mounted a disk that a
  later version had written to at the transaction before, without a word, and gone on writing: the last changes were gone.
- **A superblock with an unknown `incompat` feature is always seen as one.** Fields that such a feature may have changed
  no longer turn it into a damaged one, so the disk is refused, as it should be.
- **`COMPAT_SPACE_MAP` is a known bit**, for the map of free space (ADR-0073). Nothing writes it yet.

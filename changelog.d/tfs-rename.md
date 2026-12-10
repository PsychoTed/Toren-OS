### TFS: DFS renamed to Toren File System (format v0.5)
- The file system library is now **TFS, Toren File System** (was DFS, Disruption File System):
  directory and crate `tfs/` (`tfs-fuzz` for the fuzz package), `docs/TFS.md`, `docs/TFS_FORMAT.md`,
  CI workflow `tfs.yml` (job `tfs`), and the changelog CI rule now watches `kernel/` and `tfs/`.
- **Format v0.5:** the magic values change from `DFS-LABL`, `DFS-UBER`, `DFS-NODE`, `DFS-FSYS` to
  `TFS-LABL`, `TFS-UBER`, `TFS-NODE`, `TFS-FSYS`, and the minor version goes from 4 to 5. Nothing else in
  the format changes. v0.4 pools cannot be read (major version 0 promises no compatibility, and no real
  pools exist yet). `label_golden` gets a new sum in the same commit, as its rule requires; the old sum
  was reproduced from the new label by putting back only the old magic and minor version.
- Review findings DFS-001–012 keep their IDs; new TFS findings continue from **TFS-013**
  (CONTRIBUTING.md). Decided ADRs written before the rename (e.g. ADR-0010) still say DFS.

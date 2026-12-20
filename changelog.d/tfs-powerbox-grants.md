### Powerbox step 2: per-object file access in tfs-server (ADR-0037)

- `tfs-server` serves a new endpoint, `tfs-powerbox`, on its own thread. Unbadged (the powerbox's
  own sender) it has the path ops of an ordinary client plus `GRANT`, `REVOKE` and `REVOKE_APP`;
  `GRANT` records a grant on one file or folder and answers with a badged sender on the same
  endpoint. Calls through it name no path: `STAT`, `READ_AT`, `LIST_AT`, `OPEN` (relative, no
  `..`, never into the settings directories), `CREATE` and an atomic save
  (`REPLACE_BEGIN`/`_CHUNK`/`_COMMIT`, up to 1 MiB, one TFS transaction that keeps the file's
  object number). TFS protocol 3 goes to version 2.
- Grants key on the TFS object number, so they follow renames and fail once the file is deleted;
  badges are never reused, so a removed grant answers "access was removed" for good. At most
  4,096 grants, 1,024 per app.
- New L3 client crate `user/toren-fs` (`FileHandle`, `Grantor`, `FileError`).
- Kernel: creates the `tfs-powerbox` endpoint at file service start; `fs::powerbox_grant` gives
  the unbadged sender (for the powerbox program, step 4). The test case `tfs` runs
  `tfs-client powerbox-check`, which grants a folder and works only through the badges.
- ADR-0037 amended: one endpoint instead of `tfs-powerbox` + `tfs-object`, and saves staged in
  memory instead of a temporary file and a rename (the rename would change the object number).

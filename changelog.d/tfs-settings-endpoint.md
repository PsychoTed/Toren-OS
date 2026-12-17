### File service: rename and private settings directories (ADR-0028)
- The file service protocol gains `RENAME` (op 7): one transaction that replaces an existing file at
  the target, so a settings file is saved atomically by writing a temporary file and renaming it over
  the old one. `tfs-client` (shell and terminal) gets `mv <from> <to>`.
- `tfs-server` serves a second endpoint, `tfs-settings`, from its own thread; a lock (a notification
  used as a semaphore) keeps requests one at a time. Requests on it reach only `/system/settings` and
  `/user/settings`; requests on the ordinary `tfs` endpoint never reach them, nor may they write a file
  in place of `/system` or `/user` or rename those. Paths are checked after `.`, `..` and repeated `/`
  are removed. Denied requests fail with the new error 12, "permission denied".
- Host tests for rename and both endpoints; the QEMU case `tfs-ram` saves a settings file with the
  settings rights and checks that ordinary clients cannot read, overwrite or move it.

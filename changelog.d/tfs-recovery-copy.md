### tfs-recovery: copying files out (step 2)
- `tfs-recovery DISK cp PATH DEST` copies a file or a whole directory tree to the host. It never
  overwrites, keeps modification times, reads large files in 1 MiB pieces, and on a damaged block
  keeps what was read as `NAME.partial`, reports it and copies the rest (exit status 1).
- Names the host cannot store are escaped as `%XX` (control characters everywhere; `<>:"\|?*`,
  trailing dots and spaces, and reserved names such as `CON` on Windows) and listed.
- CI uploads a release binary for Linux, Windows and macOS as a workflow artifact.

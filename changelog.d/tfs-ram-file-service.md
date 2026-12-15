### TFS mounted from RAM: the shell's files live in a user-mode file service

- New boot module `tfs-server` owns a TFS pool on an 8 MiB RAM device (about 4 MiB for data) with
  the volume `home`, and serves it over the endpoint `tfs` (protocol 3, path-based: list, read,
  write, mkdir, remove). The kernel starts it at boot and keeps the only send capability.
- TFS stays out of the kernel: linked in, a minimal pool/volume/file path measured about 390 KiB of
  code, past the kernel's hard size limit, and it trips an LLVM error at the kernel's
  `opt-level = "s"`.
- `ls [path]`, `cat`, and the new `write <path> <text>`, `mkdir` and `rm` start the small
  `tfs-client` module per command with a send capability derived from the kernel's. `ls --json`
  is printed by the client. The built-in read-only files (`readme.txt`, `roadmap.txt`) are gone;
  the volume starts with `readme.txt`.
- Each changing request is one TFS transaction. On any error the server mounts the RAM device again
  at the last commit, so a full pool or a failed change never leaves the service unusable.
- New test case `tfs-ram` (release kernel) runs the file commands end to end; host tests cover the
  service logic and its peak heap (8.6 MiB of the server's 16 MiB heap with a full pool).
- The RAM volume is lost at restart. A disk-backed pool (0.6) replaces the RAM device behind the
  same protocol.

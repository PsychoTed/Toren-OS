### TFS: a write at an impossible offset is refused, not a crash

- A write whose offset was within a chunk of 2^64 overflowed when its cost was worked out, before the
  check of the largest file size. Programs choose that offset, so any program that could write to a file
  could stop the file service. It is now refused as any other write past the largest file size.

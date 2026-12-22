### TFS: symbolic links, permission bits and settable times
- TFS stores symbolic links and Linux permission bits, and the changed time of a file can be set: what installed Linux programs need. TFS applies no permissions and never follows a link; the file service refuses to open one, so a link cannot lead out of a granted folder.
- Existing disks work as before. The first link or permission sets the new feature `INCOMPAT_FILE_ATTRS` on the pool, and older versions of Toren then refuse to mount it. Nothing in Toren sets one yet.
- `tfs-recovery` lists links and, on Linux and macOS, copies them as links.

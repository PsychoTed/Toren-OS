### Linux: files of installed apps keep their permissions

- A Linux program now sees the permissions of files in an app or its runtime as they are, and `EROFS` when it wants to change them, as on Linux. They
  used to look read-only, and programs that copied such files got copies that they could not change later: Wine could not replace 86 files on a
  Windows program's `C:` when it was brought up to date.

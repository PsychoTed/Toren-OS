### File service: the user's own files instead of the system's

- `tfs-server` can show a file of the user's in place of one in `/system/assets`, and the original again (ADR-0064). The original is never touched. If an update brings another original, the user's file is set aside. All of it is refused until the unlock is built, so nothing can be changed yet.
- `original` on the boot line starts Toren with the system's own files. The changes stay on the disk.

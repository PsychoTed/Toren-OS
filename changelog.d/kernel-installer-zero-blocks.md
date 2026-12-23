### Installer: no old disk contents left in the system files (DOS-268)

- On a disk that had been used before, `install` and `update` left up to 75 blocks of 4 KiB inside Toren's own files as they were: the ones that are
  all zeros in the file. The boot loader, `settings-server`, `gui-control-server`, `linux-runtime` and the wallpaper could be damaged. On a disk that
  was blank, nothing was wrong.
- The installer now writes those zeros too. An installed disk is repaired by `update` from a stick with this version. The files on the disk are not affected.
- The install tests start from a disk full of old data and compare every installed file.

### tfs-recovery: checked against the installer's encrypted disk
- The `install-virtio` and `install-ahci` QEMU cases now also read the installed, encrypted disk
  from the host with `tfs-recovery`: `info`, `cp /a.txt` with the case's password, `ls` with the
  24 words the installer printed, a wrong secret gives exit status 3, and the disk image's
  SHA-256 is unchanged afterwards (log in `build/test/<case>-recovery.log`).

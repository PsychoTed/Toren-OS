### Installer: every disk in the computer, by name

- `install` shows every disk inside the computer (SATA, NVMe, SD, virtio-blk; at most 16) with a number and the names of the volumes on it,
  such as "Games". `install 2` is about disk 2. Until now only the first disk could be seen, and Toren could be installed nowhere else.
- Toren uses the files on the disk that it was started from, also when that is not the first disk, or when several have Toren on them.
- `update` finds the disk with Toren by itself, and asks when there are several.
- The AHCI driver serves every disk on its controller, up to 8. Each disk has a partition server of its own, which reaches that disk only.

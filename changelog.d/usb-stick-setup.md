### Run Toren from its stick, without another disk

- New boot entry "Set up Toren OS on this stick" (`disk=stick`): it installs Toren on the USB stick that the computer was started from, so apps,
  files and settings stay on it, encrypted or not. No driver is started for the disks inside the computer, and no other USB disk is used.
- The installer clears the first 64 KiB of the disk and not only the partition table, so that nothing takes the stick for a CD afterwards.
- New case `install-by-hand-stick`.

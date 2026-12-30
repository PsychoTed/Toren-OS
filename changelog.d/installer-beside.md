### Installer: Toren beside another system, and a size of your choice

- "Install Toren OS" can put Toren in the free space of a disk that has other partitions, such as Windows'. No existing partition is moved, shrunk or
  written, and the whole plan is shown and confirmed with the code before anything is. Until now the installer always erased the whole disk.
- You choose how much of the disk Toren gets, also on an empty one. The size cannot be changed afterwards.
- The installer shows the names that partitions have in the partition table.
- An installation that was cut off while it wrote the partition table can be finished, or started over, by running `install` again.
- Toren cannot add itself to the computer's boot list yet, so beside Windows it may have to be started from the firmware's boot menu.
- A system or update file from before this does not go onto a disk where Toren's start partition is not number 1.

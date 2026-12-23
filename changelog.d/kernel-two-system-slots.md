### Two systems on the disk: a new version is tried before it replaces the old one

- An installed disk now has two slots for the system (ADR-0058, step 2). `update` from the USB stick writes the new version into the one that is
  not in use. The start menu then offers "Toren OS, new version (not tried)", and the old version stays the usual one.
- When the new version has mounted the disk and run for a minute it becomes the usual one, and the old one stays in the menu
  as "previous version". If it does not work, turning the computer off and on starts the old one.
- A disk from before this is converted by `update` from the stick: its 256 MiB system partition is divided into a start partition and two slots.
  The partition with the files is not moved, resized or written. This first time the old version is not kept, and if the power goes
  in the middle the disk may not start until `update` has been run from the stick again.
- A new installation uses 576 MiB for the system partitions (256 before), so the smallest disk is about 1.6 GiB (1.3 before).
- The kernel asks Limine which partition it was started from, and tells the partition server when the shell and desktop have run for a
  minute. No change of the system call interface. The release kernel is 700 KiB (soft limit 512, hard limit 768).

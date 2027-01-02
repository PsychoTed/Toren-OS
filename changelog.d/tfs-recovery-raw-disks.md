### tfs-recovery is tested on disks of Windows, macOS and Linux

- CI attaches an encrypted disk to each system as a raw disk (`\\.\PhysicalDriveN`, `/dev/rdiskN`, `/dev/loopN`) and lists and copies from
  it. Until now only image files were tested there. The disk is a virtual one: on Windows and macOS nobody has read a physical disk yet.

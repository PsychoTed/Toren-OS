### Memory: compressed memory and an encrypted swap partition (ADR-0039)

- Programs together can use more memory than the computer has. What they have not used for a while is compressed in memory, and from there goes to a swap partition on the disk, encrypted with a key that exists only in the kernel until the next restart. A program notices only the time it takes to come back.
- The installer makes the partition: as large as the memory (twice that below 2 GiB, at most 16 GiB and an eighth of Toren's part of the disk), not on USB disks or memory cards. **A Toren that is already installed gets it with a new installation**, not with an update. Without it nothing changes.
- New program `swap-service`, which carries the encrypted pages to and from the disk, system call `swap` (66) and capability kind 19 for it alone. `mem` shows the swap partition's size and use.
- If the disk fails, programs that had memory there end, and more of them only if there is too little memory for the rest.
- Fixed: on a disk with more than one free space, an installation into another one than the largest was refused (DOS-359, #1305).

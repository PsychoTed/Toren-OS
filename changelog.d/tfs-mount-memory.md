### TFS: a full disk can always be unlocked (TFS-028)

- A disk with more than about 2.5 GB of data could not be unlocked after a restart: the file service ran out of memory
  while it learned which blocks are used. The data was intact, and such a disk opens again with this version.
- What a mount remembers now has a limit that the size of the disk gives, not the number or the spread of the
  files. 3 GB with Wine and Proton need 0.8 MiB instead of 21.7.
- The heap of the file service grows when it must, instead of ending the service at 16 MiB.

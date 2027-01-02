### Two self-tests failed on laptops where nothing was wrong

- `pci_mcfg` asked the IOMMU about cards that are not in the computer, which it rightly does not vouch for, so it failed on every computer where an IOMMU is on. `user_fpu` started too few programs to make one change processor on a computer with more than eight. Seen on an Asus GL753VD and GL504GV. `pci_mcfg` and `ps2_start` now say in the log what failed.

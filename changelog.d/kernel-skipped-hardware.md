### The log says which hardware was left out, and why

- PCI (DOS-240, #723): a bridge with bus numbers that cannot be right gets a line, and `hwinfo` then says that devices may be missing. A segment that is left out says for what reason, and `hwinfo` shows all functions of a machine with more than 256.
- Start (DOS-241, #724): a screen that programs cannot use, further screens, boot modules in the wrong place, a cut SMBIOS table and memory pools past the limit are now in the log and in `hwinfo`.
- A disk is looked for behind every AHCI, NVMe and SD controller, not only the first four of each kind.

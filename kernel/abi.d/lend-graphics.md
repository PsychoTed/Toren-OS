A second NVIDIA graphics card can be lent with `vm_lend`, which leaves out the pages of its registers that show its configuration, and `pci_config_write` writes 0 to its register 0x704 (ADR-0071).

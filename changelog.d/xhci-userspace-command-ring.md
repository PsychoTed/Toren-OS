### Userspace xHCI bring-up

- Boot a standalone xHCI driver with the PCI assignment, DMA and MSI
  capabilities. Start the controller, complete a No Op command via MSI
  and verify normal retirement in QEMU.

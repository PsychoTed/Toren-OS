### Changed

- The PCI code (enumeration, driver assignment, DMA and interrupt routing) moved from
  `kernel/src/arch/x86_64` to `kernel/src/arch`, so that ARM can use it next. Nothing changes on x86-64.

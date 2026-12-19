### PCI: assign the BAR an Intel LPSS I2C controller's firmware left unassigned (issue #334)
- The Asus GL504GV firmware leaves BAR0 of both LPSS I2C controllers (00:15.0, 00:15.1) at
  address 0 with memory decode off, so the kernel refused them ("BAR0 inventory") and the
  touchpad driver never ran. Linux and Windows assign such a BAR from the host bridge window.
- The kernel now does the same for this driver class only: it sizes the BAR, then takes the
  first aligned range from the Intel host bridge's TOLUD up to 0xfc00_0000 that misses every
  memory map entry (any type), every inventoried BAR and ROM, every bridge window, PCI ECAM and
  the platform interrupt controllers, writes it, checks the read-back and logs the range.
  Every function's inventory must be complete. The kernel runs no AML, so it cannot read the
  `_CRS` window; TOLUD is where those windows start on Intel platforms.
- Selftest: `pci_lpss` covers the first-fit search. Release kernel 520 -> 524 KiB on main
  (about 3 KiB of code).

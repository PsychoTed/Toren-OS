### PCI bridge BAR inventory

- Allow memory BAR sizing when an already enabled I/O decode bit is
  fixed, provided memory decode turns off and other command bits match.
- Report the conflicting PCI device identity and inventory failure in
  the automatic USB boot probe.

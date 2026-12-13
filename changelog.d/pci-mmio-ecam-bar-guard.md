### Reject PCI BARs that overlap ECAM

- Reject an entire PCI BAR when it overlaps an MCFG configuration aperture,
  including requests for non-overlapping slices of that BAR.

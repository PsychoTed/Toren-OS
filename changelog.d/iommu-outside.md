### Fixed
- `hwinfo` no longer warns about devices without an IOMMU when they are bridges or the IOMMU itself, which AMD's tables leave
  out. The log names the others.

### Fixed: the PCI Express ports of Intel's 100 and 200 series keep devices apart

- Those ports, and the ones in 6th and 7th generation U and Y processors, have the control register for Access Control Services at another
  place than the standard. Toren wrote at the standard place, which did nothing, so devices behind different ports of one chip counted
  as able to reach each other without passing the IOMMU. Toren now knows the ports by number.
- A port that cannot send up what goes between devices below it is now one group with those devices, not with its neighbours too.

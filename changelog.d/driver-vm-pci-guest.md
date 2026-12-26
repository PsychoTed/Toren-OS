### Driver VM: the next guest (6.18.70-3) has drivers for wired network cards

- Linux in the driver VM now also has PCI and the drivers for wired cards from Intel (`e1000e`, `igb`, `igc`) and Realtek (`r8169`), 0.3 MB more. Toren
  does not lend it a card yet, and images keep the guest before it until `image.txt` changes.
- ADR-0067 is decided: a network card on PCI is lent to the driver VM where an IOMMU can hold it.

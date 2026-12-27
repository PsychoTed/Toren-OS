### Added
- **Built-in Wi-Fi cards from Intel, Realtek and MediaTek are lent to the Linux guest** where an IOMMU checks them (ADR-0067). Of Intel's
  only the 7265 has its firmware yet. Not tried on a real card.
- **The guest gets up to four network cards** (`vm_lend`, ABI `vm-lend-several`), also when they can reach each other. It uses one with a
  cable, else a Wi-Fi card that has joined a network.

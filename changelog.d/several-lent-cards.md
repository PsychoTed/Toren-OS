### Added
- **Built-in Wi-Fi cards from Intel, Realtek and MediaTek are lent to the Linux guest** where an IOMMU checks them (ADR-0067).
  Tried with Intel's 7265 in an Asus GL753VD.
- **The guest gets up to four network cards** (`vm_lend`, ABI `vm-lend-several`), also when they can reach each other. It uses one with a
  cable, else a Wi-Fi card that has joined a network.

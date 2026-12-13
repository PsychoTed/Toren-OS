### PCI capability pointers

- Mask the reserved low bits of conventional PCI capability pointers and
  test malformed chains after pointer normalization (DOS-083).
- Record the verified BAR and page checks required before direct PCI
  mappings are exposed (DOS-082).

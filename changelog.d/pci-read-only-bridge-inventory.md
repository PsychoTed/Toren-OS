### Read-only PCI bridge inventory

- Keep host bridge and LPC/ISA bridge decode enabled throughout PCI
  inventory (DOS-161).
- Treat a valid PCI header with all-zero BARs and a disabled expansion
  ROM as making no conventional BAR claims. Retain the overlap checks
  and keep unknown nonzero resources fail-closed (DOS-160).

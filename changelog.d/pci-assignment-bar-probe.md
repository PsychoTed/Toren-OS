### PCI BAR sizing during assignment

- Defer eligible endpoint BAR sizing until the supervisor holds an exclusive
  device lease, before the driver grant is published (DOS-084).
- Test a zero sizing mask with a nonzero BAR base and a 64-bit BAR in the last
  endpoint slot (DOS-085).

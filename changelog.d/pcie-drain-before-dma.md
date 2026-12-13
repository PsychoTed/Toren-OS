### PCIe transaction drain before DMA

- After xHCI halt and verified bus mastering off, keep the assignment
  until PCIe Device Status reports no pending transactions. Quarantine
  on timeout or unavailable PCIe status.
- Check normal completion, bounded timeout, inaccessible configuration
  data, and malformed capability lists in the drain self-test.

### MSI-X for virtio-blk (DOS-168)

- `pci_irq_bind` (ABI 0.22) binds one MSI-X vector on PCI functions that
  have no conventional MSI. The kernel programs and unmasks only table
  entry 0, masks every other entry, and checks each write by reading it back.
- Retirement masks the function and entry 0 and disables MSI-X; assigning a
  virtio function leaves MSI-X off and masked until a driver binds.
- The virtio-blk driver routes its request queue to vector 0 and blocks on
  the notification instead of polling with `yield_now`.
- The `virtio-blk-driver` QEMU test requires one interrupt per request and
  checks that retirement masked MSI-X.

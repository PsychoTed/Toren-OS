### NVMe: kernel driver class and user-mode driver (read-only)

- New PCI driver class for NVMe I/O controllers (class 01:08:02, BAR0):
  a user-mode driver can be assigned one. Before the grant the kernel turns
  MSI-X off, disables the controller (`CC.EN` = 0, waiting up to `CAP.TO`
  for `CSTS.RDY` to clear, and first for `RDY` to rise if the controller is
  still enabling), turns bus mastering off and checks that no PCIe
  transactions are pending. Retirement disables the controller again. DMA
  limit 1 MiB. The disable sequence is a pure module with a model
  self-test. No driver starts an NVMe controller yet.
- Release kernel +2.4 KiB of text (544 KiB, over the 512 KiB soft limit
  that main already exceeded at 540 KiB).
- docs/STORAGE_DRIVERS.md: NVMe driver plan.
- `user/nvme-driver`: user-mode NVMe driver (admin queue, one I/O queue
  pair, first active namespace, MSI-X or MSI with polling fallback, PRP
  list for 64 KiB transfers, timeouts on every wait, fatal status fails
  closed). Read-only in `serve` mode; writes only in the self-test on a
  namespace with the test marker. Not started at boot yet. New QEMU case
  `nvme-driver` and kernel self-test case `nvme_driver`. Idle RAM +4 KiB
  for the extra boot module.

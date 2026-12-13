### xHCI MSI notifications

- Add ABI 0.18 for binding a single xHCI MSI vector to an existing
  notification. Program and verify PCI configuration in the kernel and
  detach the route before retiring its assignment.
- Exercise DOS-108 with two real temporary alias accesses separated by a
  controller-sized wait and contention on another CPU.

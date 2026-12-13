### Direct DMA buffers for xHCI driver grants

- Add ABI 0.16 assignment-scoped DMA allocation and mapping below 4 GiB.
  Require the xHCI grant's MAP right and keep bus mastering disabled.
- Charge pinned backing to the driver until retirement. Keep backing alive
  through CPU unmap and TLB shootdown, and keep it pinned if reset cannot
  be verified.

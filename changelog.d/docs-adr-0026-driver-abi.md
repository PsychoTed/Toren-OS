### ADR-0026: User-space driver ABI

- Define a shared user-space PCI, MMIO, DMA, and IRQ contract for USB input and storage drivers.
- Document the Full and Basic hardware security tiers and the conditions for DMA isolation.
- Reserve MSI-X table pages for the kernel and require interrupt remapping for Full (DOS-072–074).

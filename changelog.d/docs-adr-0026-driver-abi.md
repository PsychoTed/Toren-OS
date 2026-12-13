### ADR-0026: User-space driver ABI

- Define a shared user-space PCI, MMIO, DMA, and IRQ contract for USB input and storage drivers.
- Document the Full and Basic hardware security tiers and the conditions for DMA isolation.
- Require interrupt remapping for Full and restrict MSI-X table and PBA mappings by tier (DOS-072–074).
- Define the userspace I/O fast path and the Basic shared-page performance limit.

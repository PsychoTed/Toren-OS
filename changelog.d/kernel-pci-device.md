### PCI device capabilities

- Assign one PCI function per driver grant and provide aligned configuration reads through ABI 0.13.
- Keep ECAM read-only in the kernel and document the lack of ARI support (DOS-076, DOS-077).
- Test bridge traversal and multifunction devices with synthetic configuration reads (DOS-075).

### Network cards on computers without an IOMMU (ADR-0067)

- A network card on PCI, wired or Wi-Fi, now works also on a computer that has no IOMMU, or where it is off, checks no interrupts or lets the card reach another device. Until now such a card was refused.
- **It is less protected there.** Without an IOMMU someone who takes over the driver or the card could read and change everything in the computer's memory. The installer says so and asks if the card may be used. The network panel on the desktop says it too, and `security`, `hwinfo` and the log say what is missing.
- `cards = "shielded"` in `toren/boot.conf`, or `cards=shielded` on the boot line, keeps such cards off. The installer sets it if you answer no.

### A network card on PCI is lent to Linux in the driver VM (ABI `vm-lend`, ADR-0067)

- On a computer whose IOMMU checks both memory and interrupts, Toren gets online through a wired network card with Linux's
  own driver. Linux has the card's registers and only its own memory; the card reaches nothing else. The guest starts at boot then, with 64 MiB.
  Tried in QEMU with an imitated Intel card, not on real computers.
- New call `vm_lend` (60). The card is reset before and after, and is not lent when something that it can reach is in use, when it has no
  MSI, or when it cannot reset itself (as Realtek's, so far). `hwinfo` says why.
- `vm-host` imitates the PCI bus, so Linux never reaches the card's real configuration.
- Images carry the guest 6.18.70-3, with drivers for these cards.
- The kernel grows by 16 KiB, most of it for the checks and for holding the guest's memory until the card has stopped.

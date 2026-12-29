### Graphics: a second NVIDIA card can be lent to a virtual machine
- The kernel can lend a GTX 16, RTX 20, RTX 30 or RTX 40 card to a Linux guest of its own when Toren's picture is on another graphics unit, the card can reset itself, and
  the IOMMU shields it (ADR-0071). The guest never gets the registers that show the card's real configuration, and the card's sound and USB-C are not used for anything else.
  No image has such a guest yet, and it has only been tried in QEMU with an imitated card.
- A Linux guest that crashes ends at once and is started again. Before, it could jump to a firmware that a guest does not have, and go on without doing anything.

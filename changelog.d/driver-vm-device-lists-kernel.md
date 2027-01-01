### Driver VM: the kernel lends by the guests' own lists

- Which network card, sound controller or graphics card a Linux guest gets now follows from the lists made from Linux's own tables (`driver-list`, a new boot
  module). The kernel's own lists of makers and Broadcom's products are gone. What it has to know for safety stays: the kinds of devices, resets, shielding, the sound
  controllers that it can stop and the NVIDIA cards whose configuration it hides (ADR-0067, ADR-0071).
- Graphics cards of the RTX 30 and 40 series are no longer lent: the guest has no firmware for them.
- A wired network card that no driver in the guest knows is no longer lent in vain, and shows as a device without a driver. Without a list that can be read no card
  goes to a guest, and the kernel says so.

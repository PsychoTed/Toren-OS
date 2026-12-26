### Driver VM: network cards that cannot reset themselves

- A card without a reset of its own, such as Realtek's, is reset through the port above it and can then be lent to Linux (ADR-0067). It is not lent when the port leads to
  anything else, or when the card's registers show that the reset did not reach it. Tried in QEMU with an imitated Intel card without a reset of its own, not with a
  Realtek card.

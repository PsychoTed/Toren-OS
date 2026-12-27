### Driver VM: what failed when a network card is not lent (ABI `vm-lend-steps`)

- `hwinfo` says what did not work ("its addresses were not cleared by the reset") instead of "failed, see the log". The hardware log has the same line, and the card's registers from before and after the reset.
- A card gets up to a second after a reset through its port to come back clean, and its addresses are written again if they do not stay. Until now both were tried once.

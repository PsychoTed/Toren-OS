### Driver VM: what failed when a network card is not lent (ABI `vm-lend-steps`), and Realtek cards that ignore a reset (DOS-296)

- `hwinfo` says what did not work ("its addresses were not cleared by the reset") instead of "failed, see the log". The hardware log has the same line, and the card's registers from before and after the reset.
- A card gets up to a second after a reset through its port to come back clean, and its addresses are written again if they do not stay. Until now both were tried once.
- A Realtek RTL8168 that keeps its registers when its port resets it, as in an Asus GL753VD, is stopped with its own command and can then be lent. Traces of a guest that was taken over can stay in the card until the computer restarts. Its memory is given back only when the IOMMU confirms that the card is detached.

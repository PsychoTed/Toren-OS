### Driver VM: network cards that cannot be reset (DOS-296)

- A network card that ignores the reset from its port, as the Realtek RTL8723DE Wi-Fi card in an HP laptop, or that has no port of its own, is now only stopped and can then be lent to the driver VM. Until now only the wired Realtek 8111/8168 could. Its memory is given back only when the IOMMU confirms that the card is detached. Traces of a guest that was taken over can stay in the card until the computer is switched off ([ADR-0067](docs/adr/0067-lending-a-network-card-to-the-driver-vm.md)).

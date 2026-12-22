### Networking: plan for being online from the ISO, network cards in `hwinfo`

- New [docs/DRIVER_VM.md](../docs/DRIVER_VM.md): the main route. What the hypervisor prototype lacks before it
  can boot Linux and take over a network card, in steps with the kernel parts named; what the guest image
  holds, its size and license duties; which machines it covers and which it leaves out.
- New [docs/NETWORK.md](../docs/NETWORK.md): `net-service`, the USB cable fallback and what adapters and phones
  really offer, and the decision to write native drivers for one or two families of wired cards.
- ADR-0032 section 6, ADR-0022 (the USB network class as an exception; forwarding a USB device needs no
  IOMMU), ADR-0026, ADR-0034 and the roadmap follow the plan.
- `hwinfo` lists Ethernet and Wi-Fi controllers with their IDs, so the hardware test log says which
  network cards the machine has.

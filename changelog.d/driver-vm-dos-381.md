### The Linux that runs network cards has room for two

- With a cable card and a Wi-Fi card (HP 17-ak0xx) Linux had nothing left of its 64 MiB when it started the second one, and ended the program that Wi-Fi
  needs. It gets 96 MiB when it has more than one card, also where a card without an IOMMU needs the memory in one piece (#1387).

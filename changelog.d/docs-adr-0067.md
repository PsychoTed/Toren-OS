### ADR-0067: lending a network card to the driver VM (proposal)

- How a Wi-Fi or wired card on PCI goes to Linux in the driver VM, assuming that Linux is hostile: what it gets, what the kernel and `vm-host`
  keep, reset before and after, and when the answer is no. Nothing is built yet.
- Found on the way: Intel's 100 and 200 series chipsets have a register for keeping devices apart in the wrong place, so Toren's
  attempt to use it does nothing there. Devices behind them count as able to reach each other, which is safe but too strict.

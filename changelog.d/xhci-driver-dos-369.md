### USB: the network comes back every time the driver VM starts again (DOS-369)

- When the Linux with the driver for a USB network card behind a hub was started again on a slow or busy computer, `xhci-driver` could stop reading the controller's answers for ten seconds, give up the card and never give it to the next Linux. Events are now read also when something else is due.
- A device on a port of the computer itself could be left out after such a restart, if the port was ready again before the driver had looked at it.

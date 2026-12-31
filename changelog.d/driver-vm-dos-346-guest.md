### Pages with many connections load faster through a network card in the driver VM (DOS-346)

- When many connections started at once, the Linux of the driver VM had room for about 90 frames and threw the rest away, so TCP
  slowed down. It now has room for about 900 each way. Tests in QEMU show the gain with a PCI card, and none with a USB adapter.
- That Linux is a new one, `driver-vm-6.18.70-11`. Images get it when `tools/driver-vm/image.txt` says so.

### aarch64: the Raspberry Pi 5

- `tools/pi5-image.sh` makes an SD card image: the Pi's firmware starts U-Boot, which starts Limine and the same
  kernel as in QEMU. Toren starts to its prompt on a Pi 5 with all four cores.
- USB through the Pi's RP1 chip, with the same driver process as everywhere else. A keyboard and a mouse work on a Pi 5, and so does the desktop.
- The chip's hardware random number generator seeds the kernel's.
- What the kernel draws before it has its own page tables reaches the screen also when the boot loader mapped it cached.
- A serial port that never has room (switched off by the firmware) no longer slows down every character on the screen.

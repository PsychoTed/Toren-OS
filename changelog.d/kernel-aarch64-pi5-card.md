### aarch64: a card image for the Raspberry Pi 5
- `tools/pi5-image.sh` makes an SD card image: the Pi's firmware starts U-Boot, which starts Limine and the same
  kernel as in QEMU. Not yet tried on a Pi.
- A serial port that never has room (switched off by the firmware) no longer slows down every character on the screen.

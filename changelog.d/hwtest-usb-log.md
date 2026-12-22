### The hardware test saves its log again (DOS-235)

- The hardware test could not save its log on the USB stick: the USB driver's storage mode still used a fixed address from before programs got random addresses (DOS-228), and ended with a page fault. Only the hardware test uses that mode; USB keyboards and mice were not affected.
- New QEMU case `hwtest-usb-log`, run on every pull request: the hardware test must pass and its log must be on the stick.

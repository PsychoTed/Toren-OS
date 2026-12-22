### Tests: the USB driver cases wait for a slow boot (DOS-227)

- The USB input fixture gave the guest 20 s from the start of QEMU, while a passing run needs up to 19 s. On a slower runner it gave up before the keyboard was ready, and `xhci-driver` or `usb-hub-shell` failed. It now waits up to 90 s; what the cases check is the same.

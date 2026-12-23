### The driver VM keeps its USB device when the USB driver is started again

- With the `hypervisor` feature, `log save` ended the driver VM's network until the next restart: `vm-host` refused the restarted USB driver's device while it held the old one (DOS-255). The new link now replaces the old one, and for Linux the device was unplugged and plugged in.

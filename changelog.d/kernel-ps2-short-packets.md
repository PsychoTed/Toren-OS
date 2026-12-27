### PS/2 touchpads start as a mouse

- A PS/2 mouse or touchpad is reset when Toren starts. A touchpad could still send the places of the fingers, as another system or the firmware had asked it to, and the kernel took them for the movements of a mouse: the pointer jumped over the whole screen (HP 17-ak0xx, DOS-300, #1056). An ELAN touchpad that goes on with it after the reset is told to stop.
- The system log says which touchpad it is (Synaptics or ELAN), what it was set to, and how long its packets are.
- A mouse that says that it has a wheel but sends packets without one is found out by its first packets. When a byte is lost, only that packet is dropped.
- With a PS/2 mouse or touchpad the start takes as long as its reset does, up to 2 s.

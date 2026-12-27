### PS/2 mice and touchpads: packets of the wrong length

- A PS/2 mouse or touchpad that says that it has a wheel but sends packets without one is found out by its first packets, and is read as one without a wheel. Before, the pointer jumped over the whole screen. This is probably what happens on an HP 17-ak0xx (DOS-300, #1056).
- When a byte from the mouse is lost, only that packet is dropped. Before, the next ones could be read wrong too.
- The system log says how long the packets of the PS/2 mouse are, and if it is a touchpad from Synaptics or ELAN.

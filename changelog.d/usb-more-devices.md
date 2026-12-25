### Up to 16 USB devices at the same time (#649)

- The USB driver served four devices for each controller, and a hub is one of them: a hub, a keyboard, a mouse and a stick were all there was room for. Now it serves 16. Its table of devices no longer lies on the stack, and its event ring has room for all their transfers. The limits are in docs/HARDWARE.md.

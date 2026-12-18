### GUI: pointer input for applications (control protocol version 9)

- Windows can opt in to pointer events with `SelectPointer`: motion, press and release of the left,
  right and middle buttons, wheel steps and leave, in surface coordinates, in the same queue as keys.
- Only the focused window hears the pointer, and only over its content; a press there grabs the
  pointer until all its buttons are released. Title bars, desktop components and the Apps menu stay
  with the compositor. Clients that never opt in, such as the terminal, are unchanged.
- The compositor now reads the right and middle buttons and the wheel from the kernel input queue
  (they were dropped before); its own window management still uses the left button only.

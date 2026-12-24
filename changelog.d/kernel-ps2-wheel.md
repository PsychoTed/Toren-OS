### PS/2 mice can scroll

- The wheel of a PS/2 mouse, or a touchpad that acts as one, now works: the kernel asks for packets with a wheel when it turns the mouse on (#831). A mouse without one works as before.
- A key pressed in the moment the mouse is turned on is kept, and is no longer taken for the mouse's answer.

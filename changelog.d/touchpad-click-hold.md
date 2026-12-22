### Touchpad: clicks land where they were aimed

- `i2c-hid-driver` holds the pointer still while the pad is pressed and released, until the finger has clearly moved, and takes back the small motion of the last 100 ms before the press. Dragging starts after 16 counts of movement.

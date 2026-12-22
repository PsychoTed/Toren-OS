### Input stays in order between PS/2 and other devices (DOS-251)

- A click on a USB mouse or an I2C touchpad no longer overtakes a key typed before it on a PS/2 keyboard, as in many laptops, and the other way round. Before, the kernel passed on a driver's events at once, past PS/2 input that still waited.

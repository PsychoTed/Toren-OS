### Kernel console: no hidden drawing
- While a program owns the screen, the console no longer works out the pixels of text that nobody sees. Each logged
  line did that, up to a third of all processor time in the app tests under QEMU, and how much depended on
  where the drawing loop happened to land in the kernel.

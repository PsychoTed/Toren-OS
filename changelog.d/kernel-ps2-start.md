### Review findings DOS-301: the PS/2 keyboard

- **The PS/2 keyboard and its controller start from a known state.** Toren used the controller's settings and the
  keyboard as the firmware or another system left them: with the keyboard's clock off, its codes untranslated, or the
  keyboard told to be quiet or to send other codes, it would have been dead or typed the wrong letters. Both ports are
  now quiet while the settings are read, every setting Toren depends on is written, and the keyboard is told to take
  its defaults and to send. A keyboard that does not answer is used as it is.
- A key or a motion that comes just before the interrupts are on no longer leaves the interrupt line up, which could
  silence the keyboard or the mouse.
- New self-test `ps2_start`: the kernel leaves the controller and the keyboard wrong before it starts them, and checks
  that nothing of it is left.

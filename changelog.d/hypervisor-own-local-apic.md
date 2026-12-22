### Kernel: hypervisor prototype
- The guest's interrupt controller and timer are now our own small implementation, in place of a borrowed one
  that could stop the kernel on odd guest input (rest of DOS-244).
- A guest sees only a short list of CPU features, and those Linux needs to start.

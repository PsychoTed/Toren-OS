### A test stick for graphics units (ADR-0071, step 5)
- A stick that starts Linux directly on a computer and tells which of its graphics units Linux and Mesa can draw with, how
  fast, and whether a second NVIDIA card survives being reset. It has no driver for the disks inside the computer.
- `docs/DRIVER_VM.md` says what lending a graphics card needs from the kernel and `vm-host`, and how a guest can get much memory.

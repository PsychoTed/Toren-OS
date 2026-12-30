### Graphics: programs can draw through the graphics guest
- `vm-host` lets programs show memory to the graphics guest, send it Vulkan commands (Venus) and learn when they are done. Each program has connections and limits of its own.
  Tried in QEMU with a software driver in the guest, not yet on a real card, and the images do not have the guest yet (ADR-0071, docs/DRIVER_VM.md, "Graphics").
- The guest's own memory grows when programs draw and is given back afterwards. A guest that keeps it is started again.
- The recipe for the guest: `tools/driver-vm/build-graphics.sh`.
- The shell command `graphics` tells whether the guest answers.

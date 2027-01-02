### Driver VM: the kernel can start a fetched driver package

- The system now says, signed with it, which driver packages there are, which cards each drives, and the length and SHA-384 of every file (`driver-packages`, a new boot module). The first is the
  one for NVIDIA's GTX 16 and RTX 20 series.
- New system call `driver_package` (67): a program hands in the files of a package, and the kernel starts its guest from a copy of its own if that is exactly what the list says. The program chooses neither the card
  nor anything else (ADR-0071, section 3). Nothing fetches packages yet, and no program has the right to this call.
- `graphics` in the shell says when a card could be lent but no graphics guest runs.

### Linux: a graphics card for programs, the library's half

- The Linux library can answer as a virtual graphics card (`/dev/dri/renderD128`), as Mesa's Vulkan driver in Flathub's runtime expects it. That driver, unchanged,
  carried out a small Vulkan job through it on Linux. Nothing in Toren answers for the card yet, so programs do not see one and draw with the CPU as before.

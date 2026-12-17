### Fixed

- Compose managed desktop damage in RAM before publishing it to the
  framebuffer, so terminal updates never show an intermediate wallpaper.
- Double the resize grip and make managed title bars taller.

### Changed

- Use the Toren logo for the panel start button and remove the default
  wallpaper overlay.

- Publish the secure-attention marker after all trusted controls are drawn.
- Run the 20-vCPU parking test outside the parallel QEMU batch.

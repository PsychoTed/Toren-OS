### Changed

- Ship compressed PNG wallpaper layers and decode them in a separate
  startup process with bounded input, pixel count and execution time.
  Fall back to the solid desktop background if the decoder fails.

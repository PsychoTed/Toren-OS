### Release kernel size budget

- Set the release kernel's soft limit to 512 KiB and its hard limit to
  640 KiB during driver ABI work. Review the image size after the first
  successful USB boot on real hardware. Safety and performance retain
  priority over size.

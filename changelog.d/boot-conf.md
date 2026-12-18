### Added

- `toren/boot.conf` on an installed disk's ESP (ADR-0028, the boot tier):
  the installer writes the language and keyboard layout the install ran in,
  in place over a fixed-size 512-byte file, so no FAT writer is needed. The
  kernel reads it as a boot module before the unlock prompt; the boot line
  still wins. ABI 0.32: launcher op 8 (install) may carry the caller's
  `lang=<code>`.
- ADR-0028 is Decided, with its implementation status and next steps
  (Settings window, GUI terminal running the shell, app registry).

### Changed

- Kernel 524 -> 528 KiB (one page: the boot.conf reader and the install
  language). Still over the 512 KiB soft limit, like main; the kernel size
  review comes next.

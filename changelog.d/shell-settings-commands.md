### Added

- Console shell: `theme list | set <name> | reset` and `settings [list] |
  get | set | reset`, in English and Swedish. The shell gets the same
  send-only `settings` capability as the GUI terminal (not on the install
  boot); desktop layout keys stay the compositor's. `lang` also saves
  `locale.language`.

### Changed

- The kernel waits (at most 3 s) until a newly started settings service
  receives, so its startup lines come before the shell's prompt.
- Kernel 520 -> 524 KiB (one page: the shell's settings grant and the
  readiness wait). main is already over the 512 KiB soft limit; the kernel
  size review that follows the settings work addresses it.

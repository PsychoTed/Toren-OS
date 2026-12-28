### Added
- **Settings has a page Network:** whether Toren uses a network card that the computer cannot fully shield (ADR-0067). It applies from the next start. Before, only the
  installer asked. In a shell: `settings set network.cards shielded` or `all`.

### Changed
- **The language and the keyboard layout chosen in Settings apply already where the disk's password is typed** at start, on an installed disk. The settings service
  changes them in `toren/boot.conf` through the partition server, which takes only these settings (ABI `boot-conf-settings`).

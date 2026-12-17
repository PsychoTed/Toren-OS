### Added

- Start a typed desktop settings service with private TFS storage, atomic
  saves, compiled defaults and a single-call change watch. The GUI terminal
  exposes settings get and set.

### Fixed

- Keep the desktop settings service out of the kernel selftest boot fixture.
- Back up invalid settings before replacement, retry failed reads on the
  next write request, and limit outstanding watch deadlines to ten seconds.

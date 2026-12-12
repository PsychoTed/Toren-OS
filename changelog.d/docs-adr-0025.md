### ADR-0025 (proposal): secure attention key, write-only framebuffer, minimal input path
- Secure attention key detected at raw key level, never delivered to programs; on trigger the compositor
  drops all grabs, hides program windows and draws a system-owned view from its own backbuffer. Default
  Ctrl+Alt+Del, alternative Super+Esc.
- The compositor composes only in a cached RAM backbuffer and copies damaged rows one way to the
  write-combining framebuffer, through a type with no read access.
- Future user-mode input drivers: raw events only, no capabilities beyond device and compositor endpoint,
  no allocation where possible.

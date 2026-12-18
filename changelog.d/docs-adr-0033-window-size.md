### Docs: ADR-0033 section 8, window size, maximize and fullscreen

- Apps declare a default size (and optional minimum and maximum) in logical pixels; 600 x 400 without
  one; the compositor clamps it, the user can always resize, maximize fills the work area.
- Fullscreen with F11 (always) and Esc (unless the app uses Esc), the ADR-0024 indicator, SAK in
  every state; every window its own size and several apps at once.

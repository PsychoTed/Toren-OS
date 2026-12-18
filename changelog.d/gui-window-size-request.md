### GUI

- GUI control protocol version 10: apps send their window size wish in logical pixels with
  `RequestSize` (op 31: default, minimum, maximum, uses Esc) and ask for a window state with
  `RequestState` (op 32); the compositor answers `SizeRequested` (33), `StateRequested` (34) or
  `Rejected(NotAllowed)` (ADR-0033 section 8). The compositor records the wish; per-window sizes,
  maximize and fullscreen follow.
- Toolkit: `App::window()` returns a `WindowSpec` (default 600 x 400, optional min/max, uses Esc);
  `toren-app` sends it right after connecting. The calculator asks for 320 x 440 portrait, at least
  240 x 320, and keeps Esc for clearing.

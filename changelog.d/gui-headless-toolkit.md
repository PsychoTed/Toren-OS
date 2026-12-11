### GUI: first toolkit slice

- Add the standalone `toren-gui` crate with CPU rendering, keyboard focus, a semantic tree and localized button labels.
- Exercise the surface contract with explicit presentation, discard, delayed release, buffer pressure and peer recovery.
- Add a standalone SDL2 window demo for Linux and generated headless event-sequence tests.
- Share button focus between keyboard and pointer input in the Linux demo.
- Drive GUI redraws from backend events and resume after buffer release or reconnection.
- Model early buffer release, scope surface events to their connection, and exercise redraw scheduling with generated event sequences.
- Run a shared frame lifecycle scenario through SDL and headless presentation, and check the last presented image in generated tests.

### Desktop: every window has its own size (ADR-0033 section 8)

- Windows on the managed desktop no longer share one size. An app's size wish (protocol 10,
  `RequestSize`) sets its first size, clamped to the app's minimum and maximum, the work area and a
  16 MiB buffer limit; the calculator now opens at 320 × 440 instead of 192 × 80.
- The user can resize every resizable window by its edges, within the app's range; a grip that lies
  under another window belongs to the window on top. A later `RequestSize` only changes the range,
  never the size of an open window.
- Window pixels live in memory mapped per window and sized to it, freed when the window closes,
  instead of fixed static buffers (the 4.9 MB terminal buffers are gone).
- A launched app without a size wish (the terminal) opens at the ADR-0033 default of 600 × 400
  (was 640 × 400), still in whole terminal cells.
- Compositor static memory drops from 5.5 MB to 0.56 MB (bss); a 600 × 400 terminal now uses about
  1.9 MB (window plus staging), mapped only while it is open.

### Program output no longer splits the prompt

- Program output (`debug_write`) and the shell's prompt redraw, echo and
  edits take turns on one lock, so a driver line on another core can no
  longer erase part of itself or land after a half-drawn prompt.
- The xHCI driver writes each message with one call, so its lines stay
  whole.

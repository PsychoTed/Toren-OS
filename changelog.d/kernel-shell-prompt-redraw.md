### Shell: program output no longer mixes with the prompt
- Output from a program running in the background (`run ticker`) was printed after the prompt and
  the half-typed line, and the prompt was not drawn again. Now `debug_write` first erases the prompt
  and the line when the shell is waiting at it, prints the output, and the shell draws the prompt and
  the line again (with what was typed kept) when it next wakes. Cosmetic: a race with typing can at
  worst leave a stray character on screen; nothing else depends on it.

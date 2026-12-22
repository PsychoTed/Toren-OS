### Linux programs: a real terminal

- A Linux program started with `linux` has a terminal: `isatty` says yes, it can read and change the settings (single keys, hidden input, Ctrl+C as a key) and ask for the size, and its output may move the cursor. Prompts, password questions, line editors and full-screen programs need this.
- Arrows, Home, End, Insert, Delete, Escape and Ctrl with a letter reach the program as on a Linux terminal (`TERM=ansi`).

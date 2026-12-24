### Linux programs: windows get the keyboard when they are started from a terminal

- The windows of a `linux` command that the user has just typed get the focus as they open, until the user presses a key, clicks or switches window. Before, the keys still went to the terminal. When such a window closes, the terminal has the focus again.
- No program can take the focus by itself (ADR-0055). The compositor sees the Enter, and the terminal's shell gets an endpoint for that one command from it, with a badge that the kernel keeps. A program that has waited in the background cannot use another command's.
- Windows of a program that has the focus open over it, a little to the right and below, and no longer beside it.

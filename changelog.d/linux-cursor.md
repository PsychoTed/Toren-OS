### Text console: moving the cursor

- The text console and the terminal window honour the usual sequences that move the cursor and erase parts of a row or the screen (ABI 0.49, `docs/ABI.md`, "Moving the cursor"). On the text console only `console_write` does, so a program without the `console` capability cannot write over other output. Editors and line editors need them.
- Private escape sequences such as `ESC [ ? 25 l` are dropped whole; their end used to show as text.

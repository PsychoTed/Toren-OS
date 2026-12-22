### Text console: more keys, and its size

- Escape, Home, End, Insert, Delete and Ctrl with any letter are console keys now, from keyboards, the serial console and the terminal window (ABI 0.52). `keytest` names them.
- `console_size` (call 54) tells how many characters fit on the console, and a terminal window tells its size (`console_host` op 4). A shell waiting for keys is woken when the size changes.
- The shell may pass its `console` capability on to a program that it starts.

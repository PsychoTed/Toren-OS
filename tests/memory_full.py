#!/usr/bin/env python3
"""One program takes all the memory that programs can have (ADR-0039, section 2): the desktop still works.

    memory_full.py <QEMU monitor socket> <serial log>

`elftest hoard` in the terminal window holds the memory for half a minute. Meanwhile the menu and the secure attention
view open and close, and the terminal takes a command. Another
terminal does not open, and a notice says why. Then there is memory for it. Exit status 0 if all of
it was seen; QEMU is stopped at the end in either case.
"""
import sys
import time
from pathlib import Path

# `-I` leaves this folder out.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from linux_windows import changed, run  # noqa: E402


def test(toren):
    toren.type_line("run elftest hoard")
    toren.wait_until("All memory is taken", lambda s: red(s) > 100)
    before = toren.look()

    def view(what, keys):
        toren.key(keys)
        toren.wait_until(f"{what} opened", lambda s: changed(before, s) > 0.02)
        toren.key("esc")
        toren.wait_until(f"{what} closed", lambda s: changed(before, s) < 0.01)

    view("The menu", "meta_l")
    view("The secure attention view", "ctrl-alt-delete")
    # Another terminal cannot start, and the user is told.
    toren.key("meta_l")
    time.sleep(1)
    toren.key("ret")
    toren.wait_for(b"no memory for a window")
    toren.wait_until("A notice says that there is no memory", lambda s: 0.001 < changed(before, s) < 0.05)
    toren.wait_until("It went", lambda s: changed(before, s) < 0.001)
    toren.type_line("mem")
    toren.wait_until("The terminal took a command", lambda s: changed(before, s) > 0.005)
    if red(toren.look()) > red(before) * 1.3:
        raise ValueError("the memory was given back too early: nothing was tested")
    toren.wait_until("The program ended", lambda s: red(s) > red(before) * 1.3)
    toren.open_terminal(count=2)
    print("There is memory for another terminal", flush=True)


def red(screen):
    """Pixels of the terminal's bright red letters, in the upper left of the screen."""
    found = 0
    for y in range(screen.height // 2):
        row = screen.pixels[y * screen.width * 3:][:screen.width // 2 * 3]
        found += sum(r > 180 and max(g, b) < 120 and abs(g - b) < 20 for r, g, b in zip(row[0::3], row[1::3], row[2::3]))
    return found


if __name__ == "__main__":
    sys.exit(run(test))

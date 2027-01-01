#!/usr/bin/env python3
"""Start graphical Linux programs in the terminal window of Toren's desktop, and look at the screen.

    linux_windows.py <QEMU monitor socket> <serial log> windows|many-windows|gtk

The programs are on the Toren partition: `linux-window` of linux/tests/programs, whose colours are known, and
`weston-simple-shm`, a real one with the usual library for windows. Checked are the pictures, that a part of one can
change, that the program hears of the mouse and the keyboard, a menu, the buttons to close and
to maximize, that a program hears when it does not get the whole screen, that the windows go with their program, and that an open one follows another display scale. And that the desktop makes a `C:` for
the first Windows program, with an app that stands in for Wine. With `many-windows`
64 are open at once, together with two terminals. With `gtk` it is
`linux-gtk`, a program with GTK 4: typing, a drop-down list, a button, and the window's button to close it. Then the same with a title bar of its own, where Toren draws none. Then the Linux terminal `foot`, with a program in it that
reads a line and hears of Ctrl+C. Exit status 0 if all of it was seen; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import tempfile
import time
from pathlib import Path

KEYS = {" ": "spc", ".": "dot", "-": "minus", "/": "slash"}
# The colours of linux/tests/programs/window.rs, and how large its windows and the field in the middle are.
RED, GREEN, BLUE, YELLOW = [bytes.fromhex(c) for c in ("d03010", "10c040", "2040e0", "e0c020")]
MIDDLE = bytes.fromhex("e010d0")
WIDTH, HEIGHT = 320, 200
# What it draws where the mouse is, 16 by 16: for the left button, for the wheel turned towards the user, and for the
# key A without and with Shift, and for what V pastes if it is what C copied.
PRESSED, TURNED, SMALL, CAPITAL, PASTED = [
    bytes.fromhex(c) for c in ("10e0e0", "603010", "306090", "f090b0", "70b030")]
SQUARE = 16
# Its menu.
MENU = bytes.fromhex("2060f0")
MENU_WIDTH, MENU_HEIGHT = 64, 32
# The line under a button of the dock.
DOCK_MARK = b"\x56\xc8\xe8"
# Its part with a picture of its own, 40 by 40, over the yellow field and over the red one.
OVER_YELLOW, OVER_RED = [bytes.fromhex(c) for c in ("706090", "681888")]
PART = 40 * 40
FIELD = WIDTH * HEIGHT // 4
# How far a window's round corner reaches into it, and how many pixels it takes or mixes with what is below it.
RADIUS, CORNER = 11, 35
# The window of `weston-simple-shm` has a white border.
WHITE = b"\xff\xff\xff"
SIDE, BORDER = 250, 20
# The middle of a title bar's buttons, from the right edge and the top of what is below it.
CLOSE, MAXIMIZE, BAR = 23, 57, 20
# The colours of linux/tests/programs/gtk.rs, and how wide its window is: the window as it starts, after typing and after
# the button was pressed, the text field, the drop-down list, its menu, and the button.
BEFORE, TYPED, PRESSED_BUTTON, FIELD_TEXT, LIST, LIST_MENU, BUTTON = [
    bytes.fromhex(c) for c in ("205070", "207030", "702050", "e0d010", "e08010", "8040c0", "c02020")]
GTK_WIDTH = 400
# Its own title bar, and the middle of the buttons in it, from the right edge and the top.
OWN_BAR = bytes.fromhex("3060c0")
OWN_CLOSE, OWN_MAXIMIZE, OWN_BAR_MIDDLE = 22, 60, 24
# The colours of linux/tests/programs/colours.rs in a Linux terminal: at first, after a line and after Ctrl+C.
WAITS, READ, INTERRUPTED = [bytes.fromhex(c) for c in ("402090", "904010", "109060")]
FOOT = bytes.fromhex("242424")
# The compositor shows what was sent to it well within this many seconds.
PATIENCE = 60
# A place in the terminal window that no other window covers.
TERMINAL = (300, 400)


class Screen:
    """A picture of the screen."""

    def __init__(self, path):
        data = path.read_bytes()
        header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", data)
        self.width, self.height = int(header[1]), int(header[2])
        self.pixels = data[header.end():]
        if len(self.pixels) != self.width * self.height * 3:
            raise ValueError("the picture is not complete")

    def count(self, colour):
        """Whole pixels: the bytes of two others can look like one."""
        found, at = 0, self.pixels.find(colour)
        while at >= 0:
            found += at % 3 == 0
            at = self.pixels.find(colour, at + (3 if at % 3 == 0 else 1))
        return found

    def rows(self, colour, length):
        """The rows that have so many pixels of the colour side by side: the place of the first pixel in each."""
        row = self.width * 3
        for y in range(self.height):
            x = self.pixels.find(colour * length, y * row, (y + 1) * row)
            if x >= 0:
                yield x % row // 3, y


class Toren:
    def __init__(self, monitor, log, folder):
        self.monitor, self.log, self.picture = monitor, log, Path(folder) / "screen.ppm"
        self.pointer = (0, 0)

    def send(self, command):
        self.monitor.sendall(command.encode() + b"\n")
        time.sleep(0.05)

    def key(self, key):
        self.send(f"sendkey {key} 40")
        time.sleep(0.05)

    def type_line(self, line):
        for character in line:
            self.key(KEYS.get(character, character))
        self.key("ret")

    def wait_for(self, words, seconds=PATIENCE, count=1):
        deadline = time.monotonic() + seconds
        while not self.log.exists() or self.log.read_bytes().count(words) < count:
            if time.monotonic() > deadline:
                raise TimeoutError(f"no {words}")
            time.sleep(0.1)

    def open_terminal(self, count=1):
        """Open the desktop for the first terminal window, and then window number `count`."""
        if count == 1:
            self.type_line("session --desktop gui-control-server")
            self.wait_for(b"gui-control-server: powerbox connected")
        # The menu opens on the terminal.
        self.key("meta_l")
        time.sleep(2)
        self.key("ret")
        self.wait_for(b"gui-terminal: ready", count=count)

    def look(self):
        self.picture.unlink(missing_ok=True)
        self.send(f"screendump {self.picture}")
        for _ in range(50):
            try:
                return Screen(self.picture)
            except (OSError, ValueError, TypeError):
                time.sleep(0.05)
        raise TimeoutError("no picture of the screen")

    def wait_until(self, what, check):
        """Look until `check` returns something, and return that."""
        deadline = time.monotonic() + PATIENCE
        while True:
            screen = self.look()
            if seen := check(screen):
                print(what, flush=True)
                return seen
            if time.monotonic() > deadline:
                colours = {c.hex(): screen.count(c) for c in (RED, GREEN, BLUE, YELLOW, MIDDLE, WHITE)}
                raise TimeoutError(f"not seen: {what}; the colours are {colours}")
            time.sleep(0.2)

    def move(self, x, y):
        """In small steps: a mouse does not lose them."""
        while self.pointer != (x, y):
            dx, dy = (max(-50, min(50, to - at)) for to, at in zip((x, y), self.pointer))
            self.send(f"mouse_move {dx} {dy}")
            self.pointer = (self.pointer[0] + dx, self.pointer[1] + dy)
            time.sleep(0.1)

    def click(self, x, y):
        self.move(x, y)
        for buttons in (1, 0):
            self.send(f"mouse_button {buttons}")
            time.sleep(0.2)


def windows(screen):
    """How many windows of `linux-window` there are, and where the picture of the highest one begins.

    Each is a little to the right of the one before and below it, so all of them show some red on the left."""
    left = {x for x, _ in screen.rows(RED, 8)}
    highest = next(screen.rows(RED, WIDTH // 2), None)
    # Its middle was drawn too.
    return len(left), highest, screen.count(MIDDLE) == FIELD


def test_gtk(toren):
    toren.type_line("linux /linux/bin/linux-gtk")
    # The curved corners have other colours.
    row = GTK_WIDTH - 20

    def place(colour):
        """Where the first long row of the colour begins."""
        return lambda s: next(s.rows(colour, row), None)

    toren.wait_until("A window of a GTK program", place(BEFORE))
    # At the top of the window: GTK draws no title bar over it.
    left, top = x, y = toren.wait_until("Its text field", place(FIELD_TEXT))
    toren.click(x + 200, y + 15)
    for key in "hello":
        toren.key(key)
    toren.wait_until("It read what was typed", place(TYPED))
    x, y = toren.wait_until("Its list", place(LIST))
    toren.click(x + 200, y + 15)
    toren.wait_until("The list is open", place(LIST_MENU))
    toren.key("esc")
    toren.wait_until("And closed again", lambda s: s.count(LIST_MENU) == 0)
    x, y = toren.wait_until("Its button", place(BUTTON))
    toren.click(x + 200, y + 15)
    toren.wait_until("It was pressed", place(PRESSED_BUTTON))
    # The only bar is Toren's, right above the text field.
    toren.click(left + GTK_WIDTH - CLOSE, top - BAR)
    toren.wait_until("The window closed", lambda s: s.count(PRESSED_BUTTON) == 0)

    toren.type_line("linux /linux/bin/linux-gtk bar")

    def own_bar(width):
        """Where the bar begins. The window's round corners take the ends of its first rows, unless it is large."""
        def place(screen):
            row = next(screen.rows(OWN_BAR, width - 2 * RADIUS), None)
            return row and (max(row[0] - RADIUS, 0), row[1])
        return place

    x, y = toren.wait_until("A window with a title bar of its own", own_bar(GTK_WIDTH))
    # It is where Toren's bar was over the other window, so Toren draws none.
    if y > top - BAR:
        raise AssertionError(f"the bar is at {x}, {y}, and the other window was at {left}, {top}")
    toren.move(x + 100, y + OWN_BAR_MIDDLE)
    toren.send("mouse_button 1")
    # The program sees a drag when the mouse has moved a little, and then asks for the window to follow.
    toren.move(x + 130, y + OWN_BAR_MIDDLE)
    time.sleep(1)
    toren.move(x + 130, y + OWN_BAR_MIDDLE + 50)
    toren.send("mouse_button 0")
    x, y = toren.wait_until("The bar moves it", lambda s: (at := own_bar(GTK_WIDTH)(s)) and at[1] > y + 20 and at)
    toren.click(x + GTK_WIDTH - OWN_MAXIMIZE, y + OWN_BAR_MIDDLE)
    x, y = toren.wait_until("Its button makes it large", own_bar(2 * GTK_WIDTH))
    width = toren.look().width
    toren.click(width - x - OWN_CLOSE, y + OWN_BAR_MIDDLE)
    toren.wait_until("Its button closes it", lambda s: s.count(OWN_BAR) == 0)

    # The terminal has the keyboard again.
    toren.type_line("linux /linux/bin/foot -c /dev/null /bin/linux-colours")
    # Wider than that in any size of letters.
    left, top = toren.wait_until("A program in a Linux terminal", lambda s: next(s.rows(WAITS, 300), None))
    # The terminal's own colour, from edge to edge. What the program drew is above that, out of sight.
    def is_full(screen):
        return next(screen.rows(FOOT, screen.width), None)

    toren.key("f11")
    toren.wait_until("It fills the screen", is_full)
    toren.key("f11")
    toren.wait_until("And is a window again", lambda s: not is_full(s))
    # The first letter is taken back.
    for key in ["x", "backspace", *"hello", "ret"]:
        toren.key(key)
    toren.wait_until("It read a line", lambda s: next(s.rows(READ, 300), None))
    toren.key("ctrl-c")
    toren.wait_until("It was interrupted", lambda s: next(s.rows(INTERRUPTED, 300), None))
    toren.key("ret")
    toren.wait_until("The terminal closed with it", lambda s: s.count(INTERRUPTED) == 0)


def test_windows(toren):
    toren.type_line("linux /linux/bin/linux-window")
    # The lower two are in the window's corners. Toren's title bar has the upper ones.
    whole = [FIELD * 3 // 4] * 2 + [FIELD * 3 // 4 - CORNER] * 2 + [FIELD]
    toren.wait_until(
        "One window: four fields, and then another colour in the middle",
        lambda s: [s.count(c) for c in (RED, GREEN, BLUE, YELLOW, MIDDLE)] == whole)
    # It has the keyboard, without a click: the letter leaves a square where the mouse is.
    left, top = next(toren.look().rows(RED, WIDTH // 2))
    toren.move(left + 40, top + 170)
    toren.key("a")
    toren.wait_until("It got the keyboard when it opened", lambda s: next(s.rows(SMALL, SQUARE), None))
    # A line in the terminal ends the program.
    toren.click(*TERMINAL)
    toren.key("ret")
    toren.wait_until("The window went with its program", lambda s: s.count(RED) + s.count(MIDDLE) == 0)

    # One question after the other, as an installer has them. Nobody clicks.
    toren.type_line("linux /linux/bin/linux-window 3 turns")
    for number in range(3):
        # Without the square that the one before it had.
        toren.wait_until(f"Question {number + 1}", lambda s: s.count(MIDDLE) == FIELD and s.count(SMALL) == 0)
        left, top = next(toren.look().rows(RED, WIDTH // 2))
        toren.move(left + 40, top + 170)
        toren.key("a")
        toren.wait_until("It has the keyboard", lambda s: next(s.rows(SMALL, SQUARE), None))
        toren.key("ret")
    toren.wait_until("The last one went", lambda s: s.count(RED) + s.count(MIDDLE) == 0)

    # With a part that lies over it, and the mouse goes through that.
    toren.type_line("linux /linux/bin/linux-window 1 part")
    toren.wait_until("A part with a picture of its own", lambda s: s.count(OVER_YELLOW) == PART and s.count(MIDDLE) == FIELD)
    left, top = next(toren.look().rows(RED, WIDTH // 2))
    toren.click(left + 40, top + 30)
    # The mouse would cover some of it.
    toren.move(*TERMINAL)
    # The square is under its corner.
    toren.wait_until("It moved", lambda s: s.count(OVER_RED) == PART - SQUARE**2 and s.count(OVER_YELLOW) == 0)
    toren.click(left + WIDTH - CLOSE, top - BAR)
    toren.wait_until("And went with its window", lambda s: s.count(RED) + s.count(OVER_RED) == 0)

    # With its own controls, as programs with a title bar of their own have.
    toren.type_line("linux /linux/bin/linux-window 1 bar")
    toren.wait_until("A window with a bar of its own", lambda s: s.count(MIDDLE) == FIELD)

    def place(screen):
        return next(screen.rows(RED, WIDTH // 2), None)

    left, top = place(toren.look())
    toren.move(left + 40, top + 30)
    toren.send("mouse_button 1")
    # The program hears of the button, and asks.
    time.sleep(2)
    toren.move(left + 100, top + 70)
    toren.send("mouse_button 0")
    toren.wait_until("It followed the mouse", lambda s: place(s) == (left + 60, top + 40))
    toren.move(left + 40, top + 90)
    time.sleep(2)
    toren.wait_until("Until the button was released", lambda s: place(s) == (left + 60, top + 40))
    # Too late after the key, so the answer is no. The program goes on when it hears that.
    toren.key("l")
    toren.wait_until("It heard that it does not get the screen", lambda s: next(s.rows(PASTED, SQUARE), None))
    toren.key("n")
    toren.wait_until("It minimized itself", lambda s: s.count(RED) == 0)
    # The first goes to the terminal, since no window has the focus.
    for _ in range(2):
        toren.key("alt-tab")
        time.sleep(1)
    toren.wait_until("And came back", lambda s: place(s) == (left + 60, top + 40))
    # It keeps the size of its picture, which is then in the corner of the screen.
    toren.key("f")
    toren.wait_until("It maximized itself", lambda s: (place(s) or (left, top))[0] < left // 2)
    # The window covers the terminal, so its own button closes it.
    toren.click(toren.look().width - CLOSE, place(toren.look())[1] - BAR)
    toren.wait_until("And was closed with Toren's button", lambda s: s.count(RED) == 0)
    # The terminal has the keyboard again, without a click.
    toren.type_line("linux /linux/bin/linux-window 5")

    def seen(count):
        def check(screen):
            now, highest, drawn = windows(screen)
            return highest if now == count and highest and drawn else None
        return check

    left, top = toren.wait_until("Five windows", seen(5))

    def square(colour, x, y):
        """The square is whole, and around that place in the window."""
        place = (left + x - SQUARE // 2, top + y - SQUARE // 2)
        # The mouse covers some of it, but not above and left of its tip.
        return lambda s: next(s.rows(colour, SQUARE), None) == place

    toren.click(left + 40, top + 30)
    toren.wait_until("The program drew where it was clicked", square(PRESSED, 40, 30))
    toren.move(left + 280, top + 170)
    toren.send("mouse_move 0 0 -1")
    toren.wait_until("And where the wheel was turned", square(TURNED, 280, 170))
    # The click also gave the window the keyboard.
    for key, colour, x, y in (("a", SMALL, 40, 170), ("shift-a", CAPITAL, 80, 170), ("a", SMALL, 120, 140), ("v", PASTED, 160, 170)):
        toren.move(left + x, top + y)
        if key == "v":
            toren.key("c")
        toren.key(key)
        toren.wait_until(f"And what was typed ({key})", square(colour, x, y))

    def menu(left, top):
        """The menu is open in the lower right corner of the window, where there is no room for it below the mouse."""
        place = (left + WIDTH - MENU_WIDTH, top + HEIGHT - MENU_HEIGHT)
        return lambda s: next(s.rows(MENU, MENU_WIDTH), None) == place

    toren.move(left + 290, top + 180)
    toren.key("m")
    toren.wait_until("A menu", menu(left, top))
    toren.key("m")
    toren.wait_until("The next key closed it", lambda s: s.count(MENU) == 0)
    toren.click(left + WIDTH - CLOSE, top - BAR)
    left, top = toren.wait_until("The highest one was closed with its button", seen(4))
    toren.click(left + 290, top + 180)
    toren.key("m")
    toren.wait_until("Another menu", menu(left, top))
    toren.click(*TERMINAL)
    toren.wait_until("A click in another window closed it", lambda s: s.count(MENU) == 0)
    toren.key("ctrl-c")
    toren.wait_until("Ctrl+C ended the program and closed the others", lambda s: s.count(RED) + s.count(MIDDLE) == 0)

    toren.type_line("linux /linux/bin/weston-simple-shm")
    left, top = toren.wait_until("weston-simple-shm in its window", lambda s: next(s.rows(WHITE, SIDE), None))
    before = toren.look().pixels
    toren.wait_until("It moves", lambda s: s.pixels != before)
    toren.click(left + SIDE - MAXIMIZE, top - BAR)
    wide = toren.look().width * 3 // 4
    toren.wait_until("It draws in the size of the screen", lambda s: next(s.rows(WHITE, wide), None))
    place = next(toren.look().rows(WHITE, wide))
    toren.click(toren.look().width - CLOSE, place[1] - BAR)
    toren.wait_until("And was closed", lambda s: next(s.rows(WHITE, SIDE), None) is None)

    # Another display scale, chosen while a window is open.
    toren.type_line("linux /linux/bin/linux-window")
    toren.wait_until("A window at the usual scale", lambda s: s.count(MIDDLE) == FIELD)
    toren.open_terminal(2)
    for scale, times in ((200, 2), (100, 1)):
        toren.type_line(f"settings set display.scale {scale}")
        toren.wait_for(b"gui-control-server: scale %d%%" % scale, count=1 if scale == 200 else 2)
        # The terminal lies over it.
        toren.key("alt-tab")
        toren.wait_until(
            f"The open window at {scale} %",
            lambda s: s.count(MIDDLE) == FIELD * times**2 and next(s.rows(RED, WIDTH // 2 * times), None))
        # Past the other two, back to that terminal.
        for _ in range(2):
            toren.key("alt-tab")
            time.sleep(1)

    # The desktop asked for it 20 seconds after its start (linux/tests/programs/first_drive.rs).
    toren.wait_for(b"a first C: for version 7")
    print("A C: for the first Windows program", flush=True)


def test_many(toren):
    """As many windows as the user wants (ADR-0074), and the system still has the last word."""
    toren.type_line("linux /linux/bin/linux-window 24")
    toren.wait_until("Two dozen windows more, each with its button in the dock", lambda s: marks(s) == (1 + 24, 0))
    toren.open_terminal(count=2)
    time.sleep(1)
    toren.type_line("linux /linux/bin/linux-window 40")
    # Too many for a button each: one for the terminals and one for the others, each with three short lines.
    toren.wait_until("And 40 more, together in the dock", lambda s: marks(s) == (0, 6))
    # Until the last of them is there, and the picture stays as it is.
    before = toren.look()
    while time.sleep(3) or changed(before, now := toren.look()) > 0.001:
        before = now
    before = toren.look()
    toren.key("ctrl-alt-delete")
    toren.wait_until("The secure attention view opened", lambda s: changed(before, s) > 0.02)
    toren.key("esc")
    toren.wait_until("And closed", lambda s: changed(before, s) < 0.01)
    toren.click(*TERMINAL)
    toren.key("ctrl-c")
    toren.wait_until("Ctrl+C closed the 40, and the others have their buttons again", lambda s: marks(s) == (2 + 24, 0))


def marks(screen):
    """How many lines there are under the buttons of the dock, at the bottom of the screen: one for a window, longer for the
    one in front, and three short ones for a button that stands for several."""
    at = (screen.height - 9) * screen.width
    row = screen.pixels[at * 3:][:screen.width * 3]
    runs = "".join("#" if row[x:x + 3] == DOCK_MARK else " " for x in range(0, len(row), 3)).split()
    return sum(len(run) > 4 for run in runs), sum(len(run) <= 4 for run in runs)


def changed(before, after):
    """How much of the picture is another one, from every 16th pixel."""
    places = range(0, len(before.pixels), 3 * 16)
    return sum(before.pixels[at:at + 3] != after.pixels[at:at + 3] for at in places) / len(places)


def run(test):
    """Open the desktop and its terminal window, and do `test` there. The exit status."""
    with socket.socket(socket.AF_UNIX) as monitor, tempfile.TemporaryDirectory() as folder:
        toren = Toren(monitor, Path(sys.argv[2]), folder)
        # QEMU has made the socket by then, which it may not have yet when this starts.
        toren.wait_for(b"toren:/>", 120)
        monitor.connect(sys.argv[1])
        try:
            toren.open_terminal()
            test(toren)
        except TimeoutError as error:
            # Now: this process is stopped when QEMU ends.
            print(error, flush=True)
            return 1
        finally:
            toren.send("quit")
            # QEMU reads its commands until the connection ends.
            time.sleep(1)
    return 0


if __name__ == "__main__":
    sys.exit(run({"windows": test_windows, "many-windows": test_many, "gtk": test_gtk}[sys.argv[3]]))

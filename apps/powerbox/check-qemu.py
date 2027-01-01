#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO and pick a file in the powerbox's trusted dialog (ADR-0037).

Needs an ISO built with
`make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-powerbox APP_FEATURES=powerbox/test-trace`:
the compositor then opens one file pick for a window that does not exist as
soon as the powerbox connects and traces the pick's results, and the dialog
prints its semantic tree after every frame that changed it.

1. The shell makes /user/notes.txt and /user/Documents in the RAM pool, then
   `session --desktop gui-control-server` starts the managed desktop; the
   kernel starts the powerbox with it, and it connects.
2. The dialog shows /user: the folder first (selected), then the file.
3. Tab to the "open this file again later" box, Space ticks it; Down,
   Enter: the powerbox grants notes.txt and the compositor receives it
   (`pick chosen notes.txt`), then the pick ends (`pick ended done`). The
   kept grant is written to /config/powerbox/grants.
4. A second pick saves, suggesting `new.txt`: Enter creates the file (empty)
   and grants it; `ls /user` in the shell shows it.
   Enter (first dialog) and clicks where Save will be (this one), pressed
   while the dialog opens, must do nothing (GUI-171).
5. A third pick asks for the kept files (`RecentFiles`, no dialog): the
   powerbox grants notes.txt again by its object number.
6. The app's Permissions page opens and lists notes.txt; while it shows,
   the app exits and the powerbox's exit thread revokes its grants at once.
7. The desktop is dark while a dialog is in front, and not after (ADR-0070).

Usage: apps/powerbox/check-qemu.py ISO [--qemu qemu-system-x86_64] [--screenshot PNG]
"""

import argparse
import importlib.util
import os
import re
import sys
import tempfile
import time
from pathlib import Path

# The QEMU and QMP helpers of the calculator's check.
_spec = importlib.util.spec_from_file_location(
    "check_calculator", Path(__file__).resolve().parent.parent / "check-calculator.py")
calc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(calc)

TRACE = re.compile(rb"powerbox: semantics((?: \[[A-Za-z]+ \"[^\"]*\" [0-9,]+[a-z ]*\])+)\r?\n")
HELD = b"gui-control-server: press held from a new dialog"
FLAGGED = re.compile(r'\[([A-Za-z]+) "([^"]*)" [0-9,]+([a-z ]*)\]')


def flagged(transcript):
    """the dialog's newest semantic tree, with each node's flags"""
    found = TRACE.findall(transcript)
    if not found:
        return None
    return [(role, name, set(flags.split()))
            for role, name, flags in FLAGGED.findall(found[-1].decode())]


# The system's own colour (ADR-0070), and what is left of white behind a system dialog.
SYSTEM_GOLD = bytes.fromhex("d99a45")
VEILED_WHITE = 60


def tree(transcript):
    """the dialog's newest semantic tree"""
    nodes = flagged(transcript)
    return nodes and [(role, name) for role, name, _ in nodes]


def focused(transcript):
    """the name of the focused node, or None"""
    for role, name, flags in flagged(transcript) or []:
        if "focused" in flags:
            return (role, name)
    return None


def press_early(guest, press, done, chosen):
    """Press again and again while a dialog opens, as an app could trick the
    user into: the dialog must not hear it (GUI-171). Stops at the first press
    the compositor held, which is within half a second of the dialog's frame.
    """
    deadline = time.monotonic() + 90
    held = guest.transcript.count(HELD)
    while guest.transcript.count(HELD) == held:
        if chosen in guest.transcript:
            raise ValueError(f"a press made as the dialog opened picked: {chosen.decode()}")
        if time.monotonic() > deadline:
            raise ValueError("no press was held from the new dialog")
        press()
        guest.pump()
    guest.wait(done, timeout=30)
    # The dialog is ready for the user after half a second. A held press that
    # got through would have picked by then.
    time.sleep(1)
    guest.pump()
    if chosen in guest.transcript:
        raise ValueError(f"a held press picked: {chosen.decode()}")


def screen(monitor):
    """(width, height, RGB bytes) of the whole screen"""
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "dialog.ppm"
        calc.qmp(monitor, "screendump", {"filename": str(path), "format": "ppm"})
        magic, size, maximum, data = path.read_bytes().split(b"\n", 3)
    width, height = map(int, size.split())
    if magic != b"P6" or maximum != b"255" or len(data) != width * height * 3:
        raise ValueError("invalid dialog screenshot")
    return width, height, data


def check_desktop(monitor, dark):
    """The bottom 40 rows, which no dialog reaches: the wallpaper, and the dock with its white
    and coloured icons. Behind a dialog nothing there may be brighter than white after the
    compositor's veil (user/gui-control-server/src/veil.rs)."""
    deadline = time.monotonic() + 20
    while True:
        width, height, data = screen(monitor)
        brightest = max(data[(height - 40) * 3 * width:])
        if (brightest <= VEILED_WHITE) == dark:
            return
        if time.monotonic() > deadline:
            raise ValueError(f"desktop dark={dark} expected, brightest channel {brightest}")
        time.sleep(0.5)


def check_trust_border(monitor):
    """Locate the long horizontal strokes independently of the dialog position."""
    width, height, data = screen(monitor)
    marker = SYSTEM_GOLD
    rows = [data[i:i + 3 * width] for i in range(0, len(data), 3 * width)]
    lines = [i for i, row in enumerate(rows) if marker * 128 in row]
    if not lines:
        raise ValueError("no horizontal trust border")
    top, bottom = lines[0], lines[-1]
    middle = rows[(top + bottom) // 2]
    left = middle.find(marker * 3) // 3
    right = middle.rfind(marker * 3) // 3 + 2
    if left < 0 or right - left < 128 or bottom - top < 128:
        raise ValueError("missing vertical trust border")
    for x, dx in ((left, 1), (right, -1)):
        for y, dy in ((top, 1), (bottom, -1)):
            # An opaque three-pixel arc, with the extreme corner left uncovered.
            for u, v in ((0, 0), (0, 12), (1, 6), (2, 5), (5, 2), (6, 1), (12, 0)):
                col = (x + dx * u) * 3
                actual = rows[y + dy * v][col:col + 3]
                if (actual == marker) != bool(u or v):
                    raise ValueError(f"trust border at {x},{y} offset {u},{v}: {actual.hex()}")
    print("Powerbox: all four trust arcs have the fixed marker colour")
    # The dialog's own pixels start inside the 3 px border.
    return left + 3, bottom - 2


def confirm_button(transcript, corner):
    """The middle of the dialog's last button (Open or Save) on the screen.
    `corner` is the bottom left of the dialog's pixels."""
    rects = re.findall(rb'\[(Window|Button) "[^"]*" (\d+),(\d+),(\d+),(\d+)',
                       TRACE.findall(transcript)[-1])
    height = int(rects[0][4])
    x, y, w, h = map(int, rects[-1][1:])
    return corner[0] + x + w // 2, corner[1] - height + y + h // 2


def check(args, monitor):
    import subprocess
    with subprocess.Popen(
        [
            args.qemu, "-M", "q35", "-cpu", "max", "-m", "512M", "-smp", "2",
            "-nic", "none", "-cdrom", args.iso, "-display", "none",
            "-serial", "stdio", "-monitor", "none",
            "-qmp", f"unix:{monitor},server,nowait", "-no-reboot",
        ],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as qemu:
        transcript = bytearray()
        guest = calc.Guest(qemu, transcript)
        try:
            guest.wait(lambda t: b"toren:/>" in t)
            for line in (b"mkdir /user", b"write /user/notes.txt hello",
                         b"mkdir /user/Documents"):
                mark = len(transcript)
                guest.send(line)
                guest.wait(lambda t: b"toren:/>" in t[mark + len(line):])
            guest.send(b"session --desktop gui-control-server")
            guest.wait(lambda t: b"gui-control-server: powerbox connected" in t, timeout=90)
            print("Powerbox: started with the desktop and connected")

            press_early(guest, lambda: calc.key(monitor, "ret"), tree, b'"/user/Documents"')
            print("Powerbox: Enter pressed as the dialog opens does nothing")
            nodes = tree(transcript)
            buttons = [name for role, name in nodes if role == "Button"]
            if nodes[0][0] != "Window" or not nodes[0][1].startswith("Open file: ") or buttons != [
                    "Up", "Documents/", "notes.txt", "Cancel", "Open"]:
                raise ValueError(f"unexpected dialog: {nodes}")
            if ("Label", "/user") not in nodes:
                raise ValueError(f"dialog not in /user: {nodes}")
            print("Powerbox: the dialog lists /user (Documents/, notes.txt)")
            guest.wait(lambda t: b"powerbox: ready" in t)
            confirm = confirm_button(transcript, check_trust_border(monitor))
            check_desktop(monitor, dark=True)
            print("Powerbox: the desktop is dark around the dialog")
            if args.screenshot:
                calc.qmp(monitor, "screendump", {"filename": os.path.abspath(args.screenshot),
                                                 "format": "png"})

            # The new trusted dialog has the focus: the keyboard alone picks.
            # Tab to the keep box and tick it.
            # The test picks come from the first app in the Apps menu.
            keep = next((n for n in nodes if n[0] == "CheckBox" and n[1].startswith("Let ")
                         and n[1].endswith(" open this file again later")), None)
            if keep is None:
                raise ValueError(f"no keep box: {nodes}")
            label = keep[1][len("Let "):-len(" open this file again later")]
            for _ in range(12):
                before = focused(transcript)
                calc.key(monitor, "tab")
                guest.wait(lambda t, before=before: focused(t) not in (None, before), timeout=30)
                if focused(transcript) == keep:
                    break
            else:
                raise ValueError(f"Tab never reached the keep box: {flagged(transcript)}")
            calc.key(monitor, "spc")
            guest.wait(lambda t: any((role, name) == keep and "checked" in flags
                                     for role, name, flags in flagged(t) or []), timeout=30)
            print("Powerbox: Tab, Space ticks \"open this file again later\"")
            # The save dialog opens in the same place: wait for it with the
            # pointer, still in the top left corner, on its Save button.
            calc.move(monitor, *confirm)
            for name in ("down", "ret"):
                calc.key(monitor, name)
            guest.wait(lambda t: b"gui-control-server: pick chosen notes.txt" in t, timeout=30)
            guest.wait(lambda t: b"gui-control-server: pick ended done" in t, timeout=30)
            if b"powerbox: grant failed" in transcript:
                raise ValueError("the powerbox could not grant the file")
            guest.wait(lambda t: b"powerbox: kept grants saved" in t, timeout=30)
            print("Powerbox: Down, Enter grants notes.txt, keeps it and ends the pick")

            def save_dialog(t):
                """the save dialog with new.txt"""
                nodes = tree(t)
                return nodes and nodes[0][1].startswith("Save file: ") and (
                    "Label", "File name: new.txt_") in nodes
            press_early(guest, lambda: calc.click(monitor), save_dialog,
                        b"gui-control-server: pick chosen new.txt")
            print("Powerbox: a click on Save as the dialog opens does not save")
            calc.key(monitor, "ret")
            guest.wait(lambda t: b"gui-control-server: pick chosen new.txt" in t, timeout=30)
            mark = len(transcript)
            guest.send(b"ls /user")
            guest.wait(lambda t: b"new.txt" in t[mark:] and b"toren:/>" in t[mark + 8:], timeout=30)
            print("Powerbox: a save under a new name creates the file and grants it")
            chosen = b"gui-control-server: pick chosen notes.txt"
            guest.wait(lambda t: t.count(chosen) >= 2, timeout=30)
            guest.wait(lambda t: t.count(b"gui-control-server: pick ended done") >= 3, timeout=30)
            print("Powerbox: recent files grants the kept notes.txt again")

            def page(t):
                """the Permissions page listing notes.txt"""
                nodes = tree(t)
                return nodes and nodes[0] == ("Window", f"Permissions: {label}") and any(
                    name.startswith("notes.txt") for _, name in nodes)
            guest.wait(page, timeout=60)
            guest.wait(lambda t: b"powerbox: app exited, grants revoked" in t, timeout=30)
            print("Powerbox: the Permissions page lists notes.txt; "
                  "the app's exit revokes its grants while the page shows")
            check_desktop(monitor, dark=True)
            # The page is as new as any dialog: it hears no key for half a second.
            time.sleep(1)
            calc.key(monitor, "esc")
            check_desktop(monitor, dark=False)
            print("Powerbox: the desktop gets its light back when the page closes")
            return True
        except ValueError:
            sys.stderr.buffer.write(bytes(transcript[-4000:]))
            raise
        finally:
            qemu.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--screenshot", help="save a PNG of the dialog here")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="toren-powerbox-") as directory:
        try:
            check(args, os.path.join(directory, "monitor"))
        except ValueError as error:
            print(f"FAIL: {error}")
            return 1
    print("OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())

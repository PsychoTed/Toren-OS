#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO, crash an app on purpose and check that the desktop says so
(DOS-202).

Needs an ISO built with `make iso APP_FEATURES=calculator/test-trace`: a
test build of an app panics when it gets F12 (apps/toren-app, never in a
release build).

1. `session --desktop gui-control-server` opens an empty managed desktop.
2. The Apps menu (Super), Up to Calculator, Enter: the session launcher
   starts it and hands the desktop its `process` handle (ABI 0.41).
3. F12: the calculator writes its panic line and exits with 101.
4. The desktop logs `gui-desktop: app stopped unexpectedly: calculator` and
   draws the notice "Calculator stopped unexpectedly" at the top centre, in
   the theme's raised surface colour, text in the theme's text colour; the
   notice is gone after its six seconds.

Usage: crash-notice.py ISO [--qemu qemu-system-x86_64]
"""

import argparse
import importlib.util
import os
import sys
import time
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from toren_qemu import Toren  # noqa: E402

HERE = Path(__file__).resolve().parent
# Toren Night (the default theme): surface_raised and text.
SURFACE_RAISED = bytes.fromhex("304258")
TEXT = bytes.fromhex("c8ccd4")
# The notice (user/gui-control-server/src/main.rs, `Notice::new`): 8
# logical pixels per character plus 24, 28 high, 8 below the 40 px top row.
NOTICE_TOP = 40 + 8
NOTICE_HEIGHT = 28
NOTICE_TEXT = "Calculator stopped unexpectedly"


def program_rows():
    """The Apps menu's Programs rows, as user/check-gui-control.py derives them."""
    path = HERE.parent / "user" / "check-gui-control.py"
    spec = importlib.util.spec_from_file_location("check_gui_control", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.program_rows()


def screen(toren):
    filename = os.path.join(toren.directory.name, "screen.ppm")
    toren.qmp("screendump", {"filename": filename, "format": "ppm"})
    magic, size, maximum, pixels = Path(filename).read_bytes().split(b"\n", 3)
    width, height = (int(n) for n in size.split())
    if magic != b"P6" or maximum != b"255":
        raise ValueError(f"unexpected screen dump {magic!r} {size!r}")
    return width, height, pixels


def notice_rect(width):
    notice_width = min(len(NOTICE_TEXT) * 8 + 24, width)
    return ((width - notice_width) // 2, NOTICE_TOP, notice_width, NOTICE_HEIGHT)


def notice_pixels(toren):
    """(surface pixels in the notice's margin, text pixels in its line)."""
    width, _, pixels = screen(toren)
    x, y, w, h = notice_rect(width)

    def pixel(px, py):
        at = (py * width + px) * 3
        return pixels[at:at + 3]

    margin = [pixel(px, py) for px in (x + 1, x + w // 2, x + w - 2) for py in (y + 1, y + h - 2)]
    line = [pixel(px, py) for px in range(x + 12, x + w - 12) for py in range(y + 6, y + 22)]
    return margin, line


def wait(check, what, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.2)
    raise TimeoutError(what)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    args = parser.parse_args()

    entries = [row for row in program_rows() if row != "heading"]
    ups = entries.index("terminal") - entries.index("calculator")
    with Toren(args.iso, args.qemu) as toren:
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", timeout=90)
        # Keyboard launch: the menu opens on Terminal, and a keyboard launch
        # gives the new window the focus.
        toren.key("meta_l")
        for _ in range(ups):
            toren.key("up")
        toren.key("ret")
        toren.wait_serial(b"calculator: ready", timeout=60)
        margin, _ = notice_pixels(toren)
        if all(p == SURFACE_RAISED for p in margin):
            raise ValueError("the notice area already shows a notice before the crash")

        toren.key("f12")
        toren.wait_serial(b"panicked at ", timeout=30)
        toren.wait_serial(b"test-trace: deliberate panic on F12", timeout=10)
        toren.wait_serial(b"gui-desktop: app stopped unexpectedly: calculator", timeout=30)

        def shown():
            margin, line = notice_pixels(toren)
            return all(p == SURFACE_RAISED for p in margin) and TEXT in line
        wait(shown, "the desktop drew no crash notice", timeout=10)
        shown_at = time.monotonic()
        print("Crash: F12 panicked the calculator; the desktop shows "
              f"\"{NOTICE_TEXT}\" (panic line on the serial port, exit 101)")

        def gone():
            margin, _ = notice_pixels(toren)
            return not all(p == SURFACE_RAISED for p in margin)
        wait(gone, "the crash notice did not go away", timeout=15)
        print(f"Crash: the notice went away after {time.monotonic() - shown_at:.1f} s")
        if b"Process " in toren.transcript and b"(calculator) faulted" in toren.transcript:
            raise ValueError("a panic must end the app with 101, not a fault")
    print("OK")


if __name__ == "__main__":
    main()

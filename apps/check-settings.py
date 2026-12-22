#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Export the current look from the Settings app, as a user does.

Needs an ISO built with `make iso APP_FEATURES=settings/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. The shell sets a corner radius, and `launch` opens Settings through the
   Apps menu: only then has the app an identity that may ask for files.
2. Export opens the system's save dialog. Esc closes it, and Export keeps the focus.
3. Export again; Enter saves under the suggested name. The page says so.
4. The shell shows the file: the look in use, with the radius set in step 1.
"""
import sys
import time

from toren_qemu import Toren

NAME = "my-theme.toml"
DIALOG = b'powerbox: semantics [Window "Save file"'
# The trusted dialog ignores keys for half a second after it opens (GUI-171).
DIALOG_DELAY = 1


def open_dialog(toren):
    """Press Export and wait until the dialog takes keys."""
    mark = len(toren.transcript)
    toren.key("ret")
    wait_text(toren, mark, DIALOG)
    time.sleep(DIALOG_DELAY)


def wait_text(toren, mark, text, timeout=60):
    deadline = time.monotonic() + timeout
    while text not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r} in {bytes(toren.transcript[mark:])!r}")
        toren.pump()


def main(iso):
    with Toren(iso) as toren:
        # One line at a time: the serial port keeps only 64 typed bytes for a shell that is busy.
        for line in ("mkdir /user", "settings set theme.corner_radius 13"):
            mark = len(toren.transcript)
            toren.shell(line)
            wait_text(toren, mark, b"toren:/>")
        toren.launch("settings")
        toren.wait_for("Button", "Export to a file...")

        # The launched window has the focus; Tab reaches its only button.
        toren.key("tab")
        toren.wait_for("Button", "Export to a file...", "focused")
        open_dialog(toren)
        toren.key("esc")
        # The closed dialog gives the button its focus back.
        open_dialog(toren)
        if any(n.role == "Status" and n.name for n in toren.tree()):
            raise AssertionError(f"a closed dialog says something: {toren.tree()}")
        print("Settings: a closed dialog is no error, and Export still has the focus")

        toren.key("ret")
        toren.wait_for("Status", f"Saved as {NAME}")
        print("Settings: Enter in the dialog saves the theme file")

        mark = len(toren.transcript)
        toren.shell(f"cat /user/{NAME}")
        wait_text(toren, mark, b"surfaces = ")
        text = bytes(toren.transcript[mark:]).decode(errors="replace")
        for line in ('id = "my-theme"', 'base = "night"', "corner_radius = 13"):
            if line not in text:
                raise AssertionError(f"{line} is missing in {text}")
        print("Settings: the file holds the look in use")


if __name__ == "__main__":
    main(sys.argv[1])

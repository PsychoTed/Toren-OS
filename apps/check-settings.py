#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Export the look from the Settings app, import it again and try it, as a
user does.

Needs an ISO built with `make iso APP_FEATURES=settings/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. The shell sets a corner radius, and `launch` opens Settings through the
   Apps menu: only then has the app an identity that may ask for files.
2. Export opens the system's save dialog. Esc closes it, and Export keeps the focus.
3. Export again; Enter saves under the suggested name. The page says so.
4. The shell shows the file: the look in use, with the radius set in step 1.
5. The shell sets Day. Import opens the system's open dialog; Enter picks the
   exported file. The theme is listed, and the look is still Day.
6. Importing it again changes nothing, and a file that is no theme is refused.
7. Pressing the theme shows Night for 15 seconds, then Day is back. Pressed
   again and answered with Super+K, it stays.
"""
import sys
import time

from toren_qemu import Toren

NAME = "my-theme.toml"
DIALOG = b'powerbox: semantics [Window "Save file"'
OPEN_DIALOG = b'powerbox: semantics [Window "Open file"'
# The trusted dialog ignores keys for half a second after it opens (GUI-171).
DIALOG_DELAY = 1


def open_dialog(toren, dialog=DIALOG):
    """Press the focused button and wait until its dialog takes keys."""
    mark = len(toren.transcript)
    toren.key("ret")
    wait_text(toren, mark, dialog)
    time.sleep(DIALOG_DELAY)


def wait_text(toren, mark, text, timeout=60):
    deadline = time.monotonic() + timeout
    while text not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r} in {bytes(toren.transcript[mark:])!r}")
        toren.pump()


def command(toren, line):
    """Type `line` for the shell and wait until it is done: the serial port keeps only 64 typed
    bytes for a shell that is busy."""
    mark = len(toren.transcript)
    toren.shell(line)
    wait_text(toren, mark, b"toren:/>")


def focused_name(nodes):
    return next((n.name for n in nodes if "focused" in n.flags), None)


def focus(toren, name):
    """Tab to the button `name`. The next Tab waits until the app has shown where the last one
    led: a Tab too many would move on from the button after it was found (GUI-175)."""
    for _ in range(12):
        node = toren.focused()
        if node and node.name == name:
            return
        toren.key("tab")
        toren.wait(lambda nodes: focused_name(nodes) not in (None, node and node.name))
    raise AssertionError(f"Tab never reached {name!r}: {toren.tree()}")


def selected(toren, theme):
    """The shell reads the theme in use, which is the one on trial if any."""
    mark = len(toren.transcript)
    toren.shell("settings get theme.selected")
    wait_text(toren, mark, f"\n{theme}\r".encode())


def import_file(toren, status, down=1):
    focus(toren, "Import a theme...")
    open_dialog(toren, OPEN_DIALOG)
    # The folder `settings` comes first in the list.
    for _ in range(down):
        toren.key("down")
    toren.key("ret")
    toren.wait_for("Status", status)


def main(iso):
    with Toren(iso) as toren:
        command(toren, "mkdir /user")
        command(toren, "settings set theme.corner_radius 13")
        toren.launch("settings")
        toren.wait_for("Button", "Export to a file...")

        # The launched window has the focus.
        focus(toren, "Export to a file...")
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
        command(toren, f"cat /user/{NAME}")
        text = bytes(toren.transcript[mark:]).decode(errors="replace")
        for line in ('id = "my-theme"', 'base = "night"', "corner_radius = 13"):
            if line not in text:
                raise AssertionError(f"{line} is missing in {text}")
        print("Settings: the file holds the look in use")

        command(toren, "theme set day")
        command(toren, "write /user/zzz.toml not a theme")
        selected(toren, "day")
        import_file(toren, "my-theme is added. Press it to try it.")
        toren.wait_for("Button", "my-theme")
        selected(toren, "day")
        print("Settings: the import lists the theme and leaves the look alone")
        import_file(toren, "my-theme is already saved. Nothing was changed.")
        import_file(toren, "This file is not a valid theme. Nothing was added.", down=2)
        print("Settings: a second import and a broken file change nothing")

        focus(toren, "my-theme")
        toren.key("ret")
        toren.wait_for("Status", "Trying my-theme. Answer at the top of the screen to keep it.")
        selected(toren, "night")
        time.sleep(16)
        selected(toren, "day")
        toren.key("ret")
        time.sleep(2)
        selected(toren, "night")
        toren.key("meta_l", "k")
        time.sleep(16)
        selected(toren, "night")
        print("Settings: a theme on trial goes away, unless the user keeps it")


if __name__ == "__main__":
    main(sys.argv[1])

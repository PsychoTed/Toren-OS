#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO and pick a file in the powerbox's trusted dialog (ADR-0037).

Needs an ISO built with
`make iso USER_FEATURES=gui-control-server/test-powerbox APP_FEATURES=powerbox/test-trace`:
the compositor then opens one file pick for a window that does not exist as
soon as the powerbox connects and traces the pick's results, and the dialog
prints its semantic tree after every frame that changed it.

1. The shell makes /user/notes.txt and /user/Documents in the RAM pool, then
   `session --desktop gui-control-server` starts the managed desktop; the
   kernel starts the powerbox with it, and it connects.
2. The dialog shows /user: the folder first (selected), then the file.
3. Down, Enter: the powerbox grants notes.txt and the compositor receives it
   (`pick chosen notes.txt`), then the pick ends (`pick ended done`).
4. A second pick saves, suggesting `new.txt`: Enter creates the file (empty)
   and grants it; `ls /user` in the shell shows it.

Usage: apps/powerbox/check-qemu.py ISO [--qemu qemu-system-x86_64] [--screenshot PNG]
"""

import argparse
import importlib.util
import os
import re
import sys
import tempfile
from pathlib import Path

# The QEMU and QMP helpers of the calculator's check.
_spec = importlib.util.spec_from_file_location(
    "check_calculator", Path(__file__).resolve().parent.parent / "check-calculator.py")
calc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(calc)

TRACE = re.compile(rb"powerbox: semantics((?: \[[A-Za-z]+ \"[^\"]*\" [0-9,]+[a-z ]*\])+)\r?\n")


def tree(transcript):
    """the dialog's newest semantic tree"""
    found = TRACE.findall(transcript)
    if not found:
        return None
    return [(role, name) for role, name, *_ in calc.NODE.findall(found[-1].decode())]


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

            nodes = guest.wait(tree, timeout=90)
            buttons = [name for role, name in nodes if role == "Button"]
            if nodes[0] != ("Window", "Open file") or buttons != [
                    "Up", "Documents/", "notes.txt", "Cancel", "Open"]:
                raise ValueError(f"unexpected dialog: {nodes}")
            if ("Label", "/user") not in nodes:
                raise ValueError(f"dialog not in /user: {nodes}")
            print("Powerbox: the dialog lists /user (Documents/, notes.txt)")
            if args.screenshot:
                guest.wait(lambda t: b"powerbox: ready" in t)
                calc.qmp(monitor, "screendump", {"filename": os.path.abspath(args.screenshot),
                                                 "format": "png"})

            # The new trusted dialog has the focus: the keyboard alone picks.
            for name in ("down", "ret"):
                calc.key(monitor, name)
            guest.wait(lambda t: b"gui-control-server: pick chosen notes.txt" in t, timeout=30)
            guest.wait(lambda t: b"gui-control-server: pick ended done" in t, timeout=30)
            if b"powerbox: grant failed" in transcript:
                raise ValueError("the powerbox could not grant the file")
            print("Powerbox: Down, Enter grants notes.txt and ends the pick")

            def save_dialog(t):
                """the save dialog with new.txt"""
                nodes = tree(t)
                return nodes and nodes[0] == ("Window", "Save file") and (
                    "Label", "File name: new.txt_") in nodes
            guest.wait(save_dialog, timeout=30)
            calc.key(monitor, "ret")
            guest.wait(lambda t: b"gui-control-server: pick chosen new.txt" in t, timeout=30)
            mark = len(transcript)
            guest.send(b"ls /user")
            guest.wait(lambda t: b"new.txt" in t[mark:] and b"toren:/>" in t[mark + 8:], timeout=30)
            print("Powerbox: a save under a new name creates the file and grants it")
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

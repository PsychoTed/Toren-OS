#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO and open a photo in Pictures.

Needs an ISO built with `make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-menu-trace
APP_FEATURES=picture-viewer/test-trace,powerbox/test-trace`.

1. The shell copies a JPEG and a file that is no picture from a FAT disk into the home folder.
2. Pictures opens. Ctrl+O opens the system's file dialog, and the photo is picked there.
   The window gets the photo's name and size, and the photo's two colours are on the screen.
3. The file that is no picture is refused with a reason.

Usage: check-picture-viewer.py ISO [--qemu qemu-system-x86_64]
"""

import argparse
import os
import pathlib
import tempfile
import time

from fat16 import fat16
from toren_qemu import Toren

SAMPLES = pathlib.Path(__file__).resolve().parent / "picture-viewer" / "samples"
DIALOG = b'powerbox: semantics [Window "Open file: '
# The trusted dialog ignores keys for half a second after it opens (GUI-171).
DIALOG_DELAY = 1
LOGO = "256 × 171"
WALLPAPER = "1672 × 941"


def wait_text(toren, mark, text, timeout=60):
    deadline = time.monotonic() + timeout
    while text not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r} in {bytes(toren.transcript[mark:])!r}")
        toren.pump()


def copy(toren, source, target, folder="/user/"):
    mark = len(toren.transcript)
    toren.shell(f"foreign copy 1 /{source} {folder}{target}")
    wait_text(toren, mark, f"read back) to {folder}{target}".encode())


def pick(toren, down):
    """Open the dialog with Ctrl+O and pick the entry `down` rows after the first, the folder Desktop."""
    mark = len(toren.transcript)
    toren.key("ctrl", "o")
    wait_text(toren, mark, DIALOG)
    time.sleep(DIALOG_DELAY)
    for _ in range(down + 1):
        toren.key("down")
    toren.key("ret")


def colours(toren):
    """How many pixels of the screen are nearly red and nearly blue, as in the sample."""
    path = os.path.join(toren.directory.name, "screen.ppm")
    toren.qmp("screendump", {"filename": path, "format": "ppm"})
    with open(path, "rb") as dump:
        assert dump.readline() == b"P6\n"
        dump.readline(), dump.readline()
        pixels = dump.read()
    red = blue = 0
    for r, g, b in zip(pixels[::3], pixels[1::3], pixels[2::3]):
        red += r > 180 and g < 60 and b < 60
        blue += r < 60 and 40 < g < 90 and b > 170
    return red, blue


def double_click(toren, name):
    """A double click on the entry `name` in Files."""
    def row(nodes):
        return next((n for n in nodes if n.role == "ListItem" and n.name.startswith(name)), None)
    toren.app = "files"
    target = row(toren.wait(lambda nodes: row(nodes) is not None))
    toren.click(target)
    toren.click(target)


def system_opens(toren):
    """The same for a file outside the home, in the place System (ADR-0045 section 10)."""
    toren.launch("files")
    toren.home()
    toren.click(next(n for n in toren.tree() if n.role == "ListItem" and n.name == "System"))
    double_click(toren, "aad.jpg")
    toren.app = "picture-viewer"
    toren.wait_for("Window", "aad.jpg")
    toren.wait_for("Label", "48 × 32")
    print("Pictures: a file of the system opens from Files too")
    # What comes with Toren (user/tfs-server/src/shipped.rs). The wallpaper is a boot module.
    toren.key("alt", "tab")
    double_click(toren, "system")
    double_click(toren, "assets")
    for name, size in (("logo.png", LOGO), ("wallpaper.png", WALLPAPER)):
        double_click(toren, name)
        toren.app = "picture-viewer"
        toren.wait_for("Window", name)
        toren.wait_for("Label", size)
        toren.key("alt", "tab")
    print("Pictures: the logo and the wallpaper open from /system/assets")


def files_opens(toren):
    """A double click in Files (ADR-0045 section 7)."""
    toren.launch("files")
    toren.home()
    double_click(toren, "aac.bin")
    toren.wait_for("Status", "No app can open “aac.bin” yet.")
    print("Pictures: Files says when no app opens a type")
    # The name says a picture, the content does not: data to read, never run.
    double_click(toren, "aab.png")
    toren.app = "picture-viewer"
    toren.wait_for("Status", "“aab.png” is not a PNG or JPEG picture.")
    # Back to Files, and the same with the keyboard: `aaa.jpg` comes after the folder Desktop.
    toren.key("alt", "tab")
    toren.key("home")
    toren.key("down")
    toren.key("ret")
    toren.app = "picture-viewer"
    toren.wait_for("Label", "48 × 32")
    toren.wait_for("Window", "aaa.jpg")
    print("Pictures: a double click in Files opens the file here, and only as data")


def fill_home(toren):
    """Put the files of the other disk in the home."""
    # The home folder is made when it is first needed.
    mark = len(toren.transcript)
    toren.shell("mkdir /user")
    wait_text(toren, mark, b"toren:/>")
    copy(toren, "PHOTO.JPG", "aaa.jpg")
    copy(toren, "TEXT.PNG", "aab.png")
    copy(toren, "TEXT.PNG", "aac.bin")
    copy(toren, "PHOTO.JPG", "aad.jpg", "/")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        disk = os.path.join(directory, "photos.raw")
        with open(disk, "wb") as image:
            image.write(fat16({"PHOTO.JPG": (SAMPLES / "progressive.jpg").read_bytes(),
                               "TEXT.PNG": b"This is text."}))
        devices = ["-drive", f"if=none,id=photos,format=raw,file={disk}",
                   "-device", "ide-hd,bus=ide.0,drive=photos", "-boot", "order=d"]
        with Toren(options.iso, qemu=options.qemu, devices=devices) as toren:
            fill_home(toren)
            # From the Apps menu: only the launcher's apps get the dialog.
            toren.launch("picture-viewer")
            assert max(colours(toren)) < 1000
            pick(toren, 0)
            toren.wait_for("Window", "aaa.jpg")
            toren.wait_for("Label", "48 × 32")
            time.sleep(1)
            red, blue = colours(toren)
            assert red > 50_000 and blue > 50_000, (red, blue)
            print("Pictures: a photo from another disk is shown, picked in the system's dialog")
            pick(toren, 1)
            toren.wait_for("Status", "“aab.png” is not a PNG or JPEG picture.")
            print("Pictures: a file that is no picture says so")
        with Toren(options.iso, qemu=options.qemu, devices=devices) as toren:
            fill_home(toren)
            files_opens(toren)
        with Toren(options.iso, qemu=options.qemu, devices=devices) as toren:
            fill_home(toren)
            system_opens(toren)


if __name__ == "__main__":
    main()

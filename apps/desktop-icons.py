#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The icons on the desktop (ADR-0080): what is in the folder Desktop, with the pointer alone.

1. The desktop shows what is there, and what another program puts there a little later.
2. The right button on the background makes a folder and a text document, and the one on an icon copies, pastes and deletes.
3. Two clicks open a folder in a window of Files.
4. What the user made is still there after Toren has been started again.

It needs an ISO with the compositor's feature test-menu-trace and Files' test-trace.

Usage: desktop-icons.py ISO [FOLDER-FOR-PICTURES]
"""
import os
import sys
import tempfile
import time
from pathlib import Path

sys.path[:0] = [str(Path(__file__).resolve().parent)]
from toren_qemu import Toren  # noqa: E402

# The desktop begins below the top row.
DESKTOP = (0, 40)
FREE = (900, 400)


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    iso, pictures = sys.argv[1], sys.argv[2] if sys.argv[2:] else None

    def picture(name):
        if pictures:
            time.sleep(1)
            path = os.path.abspath(f"{pictures}/{name}.png")
            toren.qmp("screendump", {"filename": path, "format": "png"})

    def start():
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", 90)
        toren.app, toren.content = "desktop", DESKTOP
        toren.wait(lambda nodes: True, 60)
        toren.home()

    def icons():
        """The entries that have an icon."""
        return [n.name for n in toren.tree() if n.role == "Button"]

    def wait_icons(*names):
        toren.wait(lambda _: icons() == list(names))

    def at(name, button="left", clicks=1):
        # Long enough after the last click that they are not two of one.
        time.sleep(1)
        if name is None:
            toren.point(*FREE)
        else:
            toren.point(*toren.find("Button", name).center())
        for _ in range(clicks):
            toren.button(True, button)
            toren.button(False, button)

    def choose(where, command, shot=None):
        at(where, "right")
        toren.wait_for("MenuItem", command)
        if shot:
            picture(shot)
        toren.click(toren.find("MenuItem", command))

    def make(command, name):
        choose(None, command)
        toren.wait(lambda nodes: any(n.role == "Status" and "|" in n.name for n in nodes))
        for letter in name:
            toren.key(letter)
        picture(f"name-{name}")
        toren.key("ret")

    with tempfile.TemporaryDirectory(prefix="toren-desktop-icons-") as folder:
        disk = f"{folder}/disk.img"
        with Toren(iso, disk=disk) as toren:
            start()
            wait_icons()
            toren.shell("write /user/Desktop/hello.txt hello")
            wait_icons("hello.txt")
            picture("first")
            print("desktop: it shows what another program puts in its folder")
            make("New folder", "abc")
            wait_icons("abc", "hello.txt")
            make("New text document", "note")
            wait_icons("abc", "hello.txt", "note.txt")
            choose("hello.txt", "Copy", "icon-menu")
            choose(None, "Paste", "desktop-menu")
            toren.wait(lambda _: len(icons()) == 4)
            choose("note.txt", "Delete")
            toren.wait(lambda _: "note.txt" not in icons() and len(icons()) == 3)
            left = icons()
            picture("icons")
            print("desktop: the right button makes, copies and deletes")
            at("abc", clicks=2)
            toren.app = "files"
            nodes = toren.wait(lambda nodes: any(n.name == "This folder is empty." for n in nodes), 60)
            assert any(n.role == "Button" and n.name == "abc" for n in nodes), nodes
            picture("window")
            toren.app = "desktop"
            print("desktop: two clicks open a folder in a window of Files")
            time.sleep(2)
            toren.shell("sync")
            time.sleep(3)
        with Toren(iso, disk=disk) as toren:
            start()
            wait_icons(*left)
            print("desktop: everything is there after a new start")


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The icons on the desktop (ADR-0081): what is in the folder Desktop, with the pointer alone.

1. The desktop shows what is there, and what another program puts there a little later.
2. The right button on the background makes a folder and a text document, and the one on an icon copies, pastes and deletes.
3. Two clicks open a folder in a window of Files. What is cut on the desktop is pasted there, and the other way round (ADR-0084).
4. "Put on the desktop" in the Apps menu and "New shortcut" on the desktop make shortcuts to programs (ADR-0082), which two
   clicks start.
5. What the user made is still there after Toren has been started again.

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

    def has_folder(_):
        seen = len(toren.transcript)
        toren.shell("ls /user")
        toren.wait_serial(b"dir(s)", 30, after=seen)
        return b" Desktop/" in toren.transcript[seen:]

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
            # No icons yet can also mean that Files has not made its folder: then there is nowhere to write to.
            toren.wait(has_folder, 60)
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
            print("desktop: the right button makes, copies and deletes")
            choose("hello (2).txt", "Cut")
            at("abc", clicks=2)
            toren.app = "files"
            nodes = toren.wait(lambda nodes: any(n.name == "This folder is empty." for n in nodes), 60)
            assert any(n.role == "Button" and n.name == "abc" for n in nodes), nodes
            picture("window")
            # The window opened after the file was cut.
            toren.key("ctrl", "v")
            toren.wait(lambda nodes: any("hello (2).txt" in n.name for n in nodes))
            toren.app = "desktop"
            wait_icons("abc", "hello.txt")
            toren.app = "files"
            toren.key("ctrl", "c")
            picture("pasted")
            # The button that closes the window, which covers icons.
            toren.home()
            toren.move(876, 100)
            for down in (True, False):
                toren.button(down)
            toren.app = "desktop"
            choose(None, "Paste")
            wait_icons("abc", "hello (2).txt", "hello.txt")
            print("desktop: two clicks open a folder in a window of Files, and files are cut and copied between them")
            toren.press_in_menu("meta_l")
            time.sleep(3)
            toren.press_in_menu("esc")
            toren.select_program("calculator")
            # After "Move to" and the dock.
            toren.press_in_menu("compose", "down", "down")
            picture("put-on-the-desktop")
            toren.press_in_menu("ret")
            toren.wait(lambda _: "Calculator" in icons())
            choose(None, "New shortcut")
            time.sleep(1)
            picture("new-shortcut")
            toren.press_in_menu("down", "ret")
            toren.wait(lambda _: len(icons()) == 5)
            left = icons()
            picture("icons")
            at("Calculator", clicks=2)
            toren.app = "calculator"
            toren.wait(lambda nodes: any(n.name == "7" for n in nodes), 60)
            picture("started")
            toren.app = "desktop"
            print("desktop: shortcuts are made in two ways, and start their program")
            time.sleep(2)
            toren.shell("sync")
            time.sleep(3)
        with Toren(iso, disk=disk) as toren:
            start()
            wait_icons(*left)
            print("desktop: everything is there after a new start")


if __name__ == "__main__":
    sys.exit(main())

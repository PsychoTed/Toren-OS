#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""What Windows installers put on the desktop of their `C:` comes on Toren's (ADR-0083).

The disk has two Windows programs as installers leave them, and in place of Wine a program that does what an installer does
(linux/tests/programs/installs.rs).

1. A program that is in the Start menu and on the desktop gets one shortcut, and so does one that is only on the desktop, which
   is then in the Apps menu too. One that is only in the Start menu gets none.
2. Two clicks on a shortcut start its program. When that has ended, what it has put on its desktop is on Toren's, and nobody has
   opened the menu.
3. A shortcut that the user has deleted does not come back, also not after Toren has been started again.

It needs an ISO with the compositor's feature test-menu-trace and Files' test-trace.

Usage: windows-shortcuts.py ISO [FOLDER-FOR-PICTURES]
"""
import importlib.util
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE)]
from toren_qemu import Toren  # noqa: E402

WINE = "org.winehq.Wine"
MENU = "ProgramData/Microsoft/Windows/Start Menu/Programs"


def link(program):
    """A shortcut (.lnk) to a program."""
    target = program.encode() + b"\0"
    info = struct.pack("<7I", 28 + len(target), 28, 1, 0, 28, 0, 27 + len(target)) + target
    head = bytearray(76)
    struct.pack_into("<I", head, 0, 76)
    struct.pack_into("<I", head, 20, 2)
    return bytes(head) + info


def add(apps, user):
    """Wine's place, and the programs."""
    shell = apps / "runtimes/org.example.Platform/1/1/files/bin/sh"
    shell.parent.mkdir()
    subprocess.run(["rustc", "--edition=2024", "-O", "--target", "x86_64-unknown-linux-musl", "-C", "strip=symbols", "-o", shell,
                    HERE.parent / "linux/tests/programs/installs.rs"], check=True)
    wine = apps / "linux" / WINE / "1"
    (wine / "files/bin").mkdir(parents=True)
    shutil.copy(shell, wine / "files/bin/wine")
    (wine / "metadata").write_text(f"[Application]\nname={WINE}\nruntime=org.example.Platform/x86_64/1\ncommand=wine\n"
                                   "[Context]\nshared=network;\nsockets=wayland;pulseaudio;\n")
    for program, files in {
        # The names differ, as they do with some installers: the program is the same.
        "editor": {f"{MENU}/Editor/Editor.lnk": r"C:\Editor\editor.exe", f"{MENU}/Editor/Help.lnk": r"C:\Editor\help.exe",
                   "users/Public/Desktop/Edit text.lnk": r"C:\editor\Editor.exe", "../Later.lnk": r"C:\Editor\later.exe"},
        "only": {"users/me/Desktop/Only here.lnk": r"C:\only.exe", "users/me/Desktop/Elsewhere.lnk": r"Z:\other.exe"},
    }.items():
        prefix = user / "apps/windows" / program / "data/.wine"
        (prefix / "drive_c/users/Public/Desktop").mkdir(parents=True)
        (prefix / "toren-version").write_text("1")
        for name, target in files.items():
            path = prefix / "drive_c" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(link(target))


def check(iso, disk, folder):
    def picture(name):
        if folder:
            time.sleep(1)
            toren.qmp("screendump", {"filename": os.path.abspath(f"{folder}/{name}.png"), "format": "png"})

    def start():
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", 90)
        toren.app, toren.content = "desktop", (0, 40)
        toren.wait(lambda nodes: True, 60)

    def icons():
        return [n.name for n in toren.tree() if n.role == "Button"]

    def wait_icons(*names):
        toren.wait(lambda _: icons() == list(names), 60)

    def look():
        """The menu makes a new list each time it opens."""
        toren.press_in_menu("meta_l")
        time.sleep(3)
        toren.press_in_menu("esc")

    def at(name, button="left", clicks=1):
        # Long enough after the last click that they are not two of one.
        time.sleep(1)
        toren.home()
        toren.point(*toren.find("Button", name).center())
        for _ in range(clicks):
            toren.button(True, button)
            toren.button(False, button)

    with Toren(iso, disk=disk) as toren:
        start()
        wait_icons()
        look()
        wait_icons("Editor", "Only here")
        picture("both")
        toren.select_program("windows.only/users/me/Desktop/Only here.lnk")
        toren.press_in_menu("esc")
        print("desktop: it has what the installers have put there, once, and the menu has that too")
        at("Only here", "right")
        toren.wait_for("MenuItem", "Delete")
        toren.click(toren.find("MenuItem", "Delete"))
        wait_icons("Editor")
        look()
        time.sleep(3)
        assert icons() == ["Editor"], icons()
        print("desktop: one that the user has deleted stays away")
        at("Editor", clicks=2)
        wait_icons("Editor", "Later")
        picture("later")
        print("desktop: two clicks start the program, and what it installs comes when it is done")
        time.sleep(2)
        toren.shell("sync")
        time.sleep(3)
    with Toren(iso, disk=disk) as toren:
        start()
        look()
        time.sleep(3)
        wait_icons("Editor", "Later")
        print("desktop: the same after a new start")


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    spec = importlib.util.spec_from_file_location("app_rights", HERE / "app-rights.py")
    made = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(made)
    with tempfile.TemporaryDirectory(prefix="toren-windows-shortcuts-") as folder:
        check(sys.argv[1], str(made.make_disk(Path(folder), add=add)), sys.argv[2] if sys.argv[2:] else None)


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The groups of the Apps menu (ADR-0036 section 4), with an installed Linux app on the disk.

1. Toren's own programs and the app stand in the same group, and the app is where its desktop file says.
2. The Menu key and "Move to" put a program in another group at once, one of Toren's own and the installed one.
3. Both are still there after Toren has been started again.
4. In the right pane the pointer's right button asks the same.
5. The same question pins both to the dock, where they are after a new start too. There a click starts a program, and the right button
   has a menu that unpins it, and that closes its window.
6. "Put on the desktop" makes a shortcut to the installed app, and two clicks there start it (ADR-0082).

It needs an ISO with the compositor's feature test-menu-trace.

Usage: menu-groups.py ISO [FOLDER-FOR-PICTURES]
"""
import importlib.util
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE)]
from toren_qemu import Toren  # noqa: E402

ENTRY = "[Desktop Entry]\nName=Alpha Mines\nCategories=Office;Game;\n"


def app_rights():
    spec = importlib.util.spec_from_file_location("app_rights", HERE / "app-rights.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def rows(toren, group):
    """The programs in a group, from the first to the last. The menu is closed again."""
    line, last, found = toren.open_group(group), None, []
    while line != last:
        found.append(line.split(" app:")[1])
        line, last = toren.press_in_menu("down"), line
    toren.press_in_menu("esc")
    return found


def move(toren, app, downs, picture=None):
    """Move an app with the keyboard: to the first of the other groups, or so many further down."""
    toren.select_program(app)
    # "Move to" is the first answer for a program that is not for Windows.
    # QEMU's "menu" is another key.
    toren.press_in_menu("compose")
    picture("question")
    toren.press_in_menu("ret")
    picture("groups")
    toren.press_in_menu(*["down"] * downs, "ret")
    picture("moved")
    toren.press_in_menu("esc")


def pin(toren, app, picture):
    """Pin an app to the dock with the keyboard, or unpin it."""
    toren.select_program(app)
    toren.press_in_menu("compose", "down")
    picture("pin")
    toren.press_in_menu("ret", "esc")


def dock(toren, *expected):
    """Wait until the dock has these entries after the terminal's: where to click each."""
    until = time.monotonic() + 20
    while True:
        lines = bytes(toren.transcript).decode(errors="replace").split("gui-dock-end")
        # The last whole list.
        lines = [line.split("gui-dock: ")[1].split() for line in lines[-2].splitlines() if "gui-dock: " in line]
        if [" ".join(line[2:]) for line in lines] == ["app terminal", *expected]:
            return {line[3]: (int(line[0]), int(line[1])) for line in lines}
        if time.monotonic() > until:
            raise AssertionError(f"the dock has {lines}, not {expected}")
        toren.pump()


def click(toren, place, button="left"):
    toren.home()
    toren.move(*place)
    toren.button(True, button)
    toren.button(False, button)


def choose(toren, place, row, picture):
    """Choose a row of the menu that the right button opens on an entry in the dock."""
    mark = len(toren.transcript)
    click(toren, place, "right")
    toren.wait_serial(b"gui-popup: ", 10, after=mark)
    time.sleep(1)
    picture(f"dock-menu-{row}")
    line = bytes(toren.transcript[mark:]).split(b"gui-popup: ")[1].split(b"\n")[0]
    x, y, _ = map(int, line.split())
    click(toren, (x + 20, y + 24 * row + 12))


def check(iso, disk, folder, app):
    def picture(name):
        if folder:
            # The menu is drawn after it has said what is selected.
            time.sleep(1)
            toren.qmp("screendump", {"filename": os.path.abspath(f"{folder}/{name}.png"), "format": "png"})

    with Toren(iso, disk=disk) as toren:
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", 90)
        # The list of installed apps comes a little after the menu has opened for the first time.
        toren.press_in_menu("meta_l")
        time.sleep(3)
        picture("programs")
        toren.press_in_menu("esc")
        games, tools = rows(toren, "games"), rows(toren, "tools")
        assert games[0] == app and "echo-grid" in games, games
        assert "settings" in tools and "disks" in tools, tools
        print("menu: Toren's own programs and an installed one stand in the group that they say")
        move(toren, app, 1, picture)
        assert app not in rows(toren, "games") and rows(toren, "tools")[0] == app
        move(toren, "calculator", 0, picture)
        assert "calculator" in rows(toren, "games") and "calculator" not in rows(toren, "programs")
        print("menu: a program is in another group as soon as the user has moved it")
        pin(toren, "calculator", picture)
        pin(toren, app, picture)
        dock(toren, "app calculator", f"app {app}")
        picture("dock")
        print("dock: one of Toren's own programs and an installed one are pinned from the menu")
        assert b"could not" not in toren.transcript
        # The disk has it before QEMU is stopped.
        time.sleep(2)
        toren.shell("sync")
        time.sleep(3)
    with Toren(iso, disk=disk) as toren:
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", 90)
        toren.press_in_menu("meta_l")
        time.sleep(3)
        toren.press_in_menu("esc")
        assert rows(toren, "tools")[0] == app
        assert "calculator" in rows(toren, "games") and "calculator" not in rows(toren, "programs")
        print("menu: a new start of Toren keeps where the user has put them")
        # The button asks too: its second answer is no, and the menu is as before.
        toren.open_group("tools")
        toren.home()
        toren.move(8 + 128 + 60, 36 + 12)
        toren.button(True, "right")
        toren.button(False, "right")
        time.sleep(1)
        picture("button")
        line = toren.press_in_menu("ret", "ret")
        toren.press_in_menu("esc")
        assert line.startswith("tools ") and app not in rows(toren, "tools")
        assert app in rows(toren, "programs")
        print("menu: the right button asks the same")
        places = dock(toren, "app calculator", f"app {app}")
        choose(toren, places[app], 1, picture)
        places = dock(toren, "app calculator")
        print("dock: both were there after a new start, and its own menu unpins")
        click(toren, places["calculator"])
        places = dock(toren, "window calculator")
        time.sleep(3)
        choose(toren, places["calculator"], 2, picture)
        dock(toren, "app calculator")
        print("dock: a click starts a pinned program, and the menu closes its window")
        toren.select_program(app)
        toren.press_in_menu("compose", "down", "down")
        toren.app, toren.content = "desktop", (0, 40)
        toren.press_in_menu("ret")
        nodes = toren.wait(lambda nodes: any(n.role == "Button" for n in nodes))
        picture("shortcut")
        icon = next(n for n in nodes if n.role == "Button")
        mark = len(toren.transcript)
        toren.home()
        toren.point(*icon.center())
        for down in (True, False, True, False):
            toren.button(down)
        toren.wait_serial(b"rights: ", 60, after=mark)
        picture("started")
        print("desktop: a shortcut from the menu starts the installed program")


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    made = app_rights()
    folder = Path(tempfile.mkdtemp(prefix="toren-menu-groups-"))
    try:
        disk = made.make_disk(folder, ENTRY)
        check(sys.argv[1], str(disk), sys.argv[2] if sys.argv[2:] else None, made.APP)
    finally:
        shutil.rmtree(folder)


if __name__ == "__main__":
    sys.exit(main())

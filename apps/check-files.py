#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Use the file manager as a user does, on the real file service.

Needs an ISO built with `make iso TEXT_FIRST=1 APP_FEATURES=files/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. The shell makes files; `launch` opens Files through the Apps menu: only
   then has it an identity that may ask for the home folder.
2. The home shows the shell's files, and neither the settings nor the other
   apps' data.
3. A double click opens a folder in place, and Backspace goes back up.
4. A new folder, a copy, a new name and a move, with the keyboard; the shell
   sees the result.
5. Shift+Delete asks, and then removes a folder with everything in it.
6. Delete moves a folder to the trash, out of the home;
   Restore puts it back with its contents, and Empty takes it for
   good. Delete is chosen in the menu of a row and in the one behind the button Menu.
7. A place that did not exist is made when it is clicked.
8. The place System shows the volume from its root, and nothing in
   it can be changed. The home in it opens as the home.
9. A file in /system/assets is replaced after a yes behind Ctrl+Alt+Del, and
   the original comes back.
10. What an app has saved shows after such a yes, and not after "Lock now".
11. The shell walks into a folder with `cd`, and its commands start there.
12. On a disk: pictures of the user's instead of the wallpaper and the logo
    are on the desktop after the next start. A file that is no picture is not used.
13. A desktop that has run for a minute counts as working. After two starts
    that ended sooner, but not by `shutdown`, the user's picture is left out, until the user asks for
    it again.
14. "Undo changes" brings every original back, and then the user's file again.
15. A Linux program starts from its file after a yes to the powerbox: without a network and the user's files, and with nothing
    left from the last time. A file that is no program does not.
16. The title bar that Files draws itself moves, maximizes, restores, minimizes and closes the window (ADR-0070).

Usage: check-files.py ISO [--screenshot PNG]
"""
import argparse
import os
import struct
import subprocess
import sys
import tempfile
import time
import zlib

from fat16 import beside_toren
from toren_qemu import Toren

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEXT = "the same bytes"
# Rows in the sidebar, which come before the open folder's in the tree.
PLACES = 11


def command(toren, line, folder="/"):
    """Type `line` for the shell and wait until it is done, in `folder`; what it wrote."""
    mark = len(toren.transcript)
    toren.shell(line)
    deadline = time.monotonic() + 60
    while f"toren:{folder}>".encode() not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no prompt after {line!r}: {bytes(toren.transcript[mark:])!r}")
        toren.pump()
    return bytes(toren.transcript[mark:]).decode(errors="replace")


def rows(nodes):
    """The names in the open folder: every row but the sidebar's."""
    names = [n.name for n in nodes if n.role == "ListItem"]
    return names[PLACES:]


def row(toren, name):
    """The row of the entry `name`."""
    found = [n for n in toren.tree() if n.role == "ListItem"][PLACES:]
    return next(n for n in found if n.name.startswith(name))


def wait_rows(toren, *names):
    """Wait until the open folder has exactly these entries, in this order."""
    def same(nodes):
        shown = rows(nodes)
        return len(shown) == len(names) and all(s.startswith(n) for s, n in zip(shown, names))
    toren.wait(same)


def place(toren, name):
    """Click a place in the sidebar."""
    toren.click(next(n for n in toren.tree() if n.role == "ListItem" and n.name == name))


def type_name(toren, text):
    for ch in text:
        toren.key({".": "dot"}.get(ch, ch))


def screenshot(toren, path):
    """The whole screen as a PNG."""
    time.sleep(1)
    with tempfile.TemporaryDirectory() as directory:
        dump = os.path.join(directory, "screen.png")
        toren.qmp("screendump", {"filename": dump, "format": "png"})
        subprocess.run(["cp", dump, path], check=True)


def panel_shows(toren, state, mark):
    """Wait until the panel says that the system is `state`, open or locked, after `mark`."""
    deadline = time.monotonic() + 30
    while f"gui-tray: system {state}".encode() not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"the panel does not show that the system is {state}")
        toren.pump()


def unlock_system(toren, picture=None):
    """In a folder of the system: ask for the unlock, and answer behind Ctrl+Alt+Del."""
    toren.click(toren.find("Button", "Change system files…"))
    toren.wait(lambda nodes: any(n.name.startswith("Press Ctrl+Alt+Del") for n in nodes))
    mark = len(toren.transcript)
    toren.key("ctrl", "alt", "delete")
    time.sleep(3)
    if picture:
        screenshot(toren, picture.replace(".png", "-unlock.png"))
    toren.key("ret")
    panel_shows(toren, "open", mark)
    toren.wait(lambda nodes: any(n.name == "Lock now" for n in nodes))


def replace_system_file(toren, source, target, picture=None):
    """From the home: put a copy of the user's file `source` in the place of the system's `target`."""
    toren.key("f5")
    toren.wait(lambda nodes: any(n.startswith(source) for n in rows(nodes)))
    toren.click(row(toren, source))
    toren.key("ctrl", "c")
    toren.wait_for("Status", f"“{source}” is copied when you paste it.")
    place(toren, "System")
    toren.wait(lambda nodes: any(n.startswith("system") for n in rows(nodes)))
    for name, inside in (("system", "assets"), ("assets", target)):
        toren.click(row(toren, name))
        toren.key("ret")
        toren.wait(lambda nodes: any(n.startswith(inside) for n in rows(nodes)))
    unlock_system(toren, picture)
    toren.wait(lambda nodes: any(n.name.startswith("Unlocked for 10 more min.") for n in nodes))
    toren.click(row(toren, target))
    toren.click(toren.find("Button", "Replace"))
    toren.wait(lambda nodes: any("is now your own file" in n.name for n in nodes))


def change_system_file(toren, picture):
    """From the home: replace the logo with a file of the user's, and go back to the original."""
    command(toren, f"write /user/mine.png {TEXT}")
    replace_system_file(toren, "mine.png", "logo.png", picture)
    if TEXT not in command(toren, "cat /system/assets/logo.png"):
        raise AssertionError("the user's file is not shown")
    if picture:
        screenshot(toren, picture.replace(".png", "-changed.png"))
    toren.click(toren.find("Button", "Restore the original"))
    toren.wait_for("Status", "“logo.png” is the original again.")
    if TEXT in command(toren, "cat /system/assets/logo.png"):
        raise AssertionError("the original is not back")
    mark = len(toren.transcript)
    toren.click(toren.find("Button", "Lock now"))
    toren.wait(lambda nodes: any(n.name == "Change system files…" for n in nodes))
    panel_shows(toren, "locked", mark)
    print("Files: a system file is replaced after an unlock, and its original comes back")


def open_app_data(toren):
    """What an app saved shows only after the unlock, and can be copied out. Locking closes it."""
    for line in ("mkdir /user/apps", "mkdir /user/apps/game", f"write /user/apps/game/best.txt {TEXT}"):
        command(toren, line)
    place(toren, "App data")
    toren.wait(lambda nodes: any(n.name == "Here is what your apps have saved" for n in nodes))
    toren.click(toren.find("Button", "Open app data…"))
    toren.wait(lambda nodes: any(n.name.startswith("Press Ctrl+Alt+Del") for n in nodes))
    toren.key("ctrl", "alt", "delete")
    time.sleep(3)
    toren.key("ret")
    toren.wait(lambda nodes: any(n.startswith("game") for n in rows(nodes)))
    toren.click(row(toren, "game"))
    toren.key("ret")
    toren.wait(lambda nodes: any(n.startswith("best.txt") for n in rows(nodes)))
    toren.click(row(toren, "best.txt"))
    toren.key("ctrl", "c")
    toren.wait_for("Status", "“best.txt” is copied when you paste it.")
    toren.click(toren.find("Button", "Lock now"))
    toren.wait(lambda nodes: any(n.name == "Here is what your apps have saved" for n in nodes))
    print("Files: the apps' private data opens after an unlock, and closes again")


def png(colour, width, height):
    """A PNG file that is `colour` all over."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress((b"\0" + colour * width) * height)) + chunk(b"IEND", b""))


def share(toren, colour):
    """How much of the screen is `colour`."""
    path = os.path.join(toren.directory.name, "screen.ppm")
    toren.qmp("screendump", {"filename": path, "format": "ppm"})
    with open(path, "rb") as dump:
        assert dump.readline() == b"P6\n"
        dump.readline(), dump.readline()
        pixels = dump.read()
    return sum(all(abs(shown - wanted) < 15 for shown, wanted in zip(pixel, colour))
               for pixel in zip(pixels[::3], pixels[1::3], pixels[2::3])) * 3 / len(pixels)


RED = b"\xff\0\0"
# Of linux/tests/programs/window.rs.
GREEN = b"\x10\xc0\x40"
BLUE = b"\0\0\xff"
# Toren Night's accent, and the gold that only system dialogs have (ADR-0070).
ACCENT = b"\x56\xc8\xe8"
GOLD = b"\xd9\x9a\x45"


def desktop(toren):
    toren.shell("session --desktop gui-control-server")
    toren.wait_serial(b"gui-launcher: ready", timeout=90)
    time.sleep(3)


def left_out(toren, picture):
    """The user's wallpaper was left out: Files says so, and uses it again."""
    if picture:
        screenshot(toren, picture.replace(".png", "-left-out.png"))
    toren.open("files", timeout=120)
    toren.home()
    place(toren, "System")
    toren.wait(lambda nodes: any(n.name.startswith("Your own system files are not used") for n in nodes))
    unlock_system(toren)
    if picture:
        screenshot(toren, picture.replace(".png", "-use-again.png"))
    toren.click(toren.find("Button", "Use them again"))
    toren.wait_for("Status", "Your own system files are used again from the next start.")
    toren.click(toren.find("Button", "Lock now"))
    toren.wait(lambda nodes: any(n.name == "Change system files…" for n in nodes))
    place(toren, "Home")


def undo_all(toren, picture):
    """Every file of the system is the original again."""
    toren.open("files", timeout=120)
    toren.home()
    place(toren, "System")
    toren.wait(lambda nodes: any(n.startswith("system") for n in rows(nodes)))
    unlock_system(toren)
    toren.click(toren.find("Button", "Undo changes…"))
    toren.wait(lambda nodes: any(n.startswith("The system as it came") for n in rows(nodes)))
    toren.click(row(toren, "The system as it came"))
    toren.click(toren.find("Button", "Go back"))
    toren.wait(lambda nodes: any("Use the original of every" in n.name for n in nodes))
    if picture:
        screenshot(toren, picture.replace(".png", "-undo-question.png"))
    mark = len(toren.transcript)
    toren.key("ret")
    toren.wait_for("Status", "Every system file is the original again.")
    assert b"every system file is the original again" in toren.transcript[mark:]
    for name, inside in (("system", "assets"), ("assets", "wallpaper.png")):
        toren.click(row(toren, name))
        toren.key("ret")
        toren.wait(lambda nodes: any(n.startswith(inside) for n in rows(nodes)))
    assert not any("Your own" in n.name for n in toren.tree())
    # That was saved first, so it can be undone too.
    toren.click(toren.find("Button", "Undo changes…"))
    toren.wait(lambda nodes: len(rows(nodes)) == 2 and rows(nodes)[0].startswith("As it was 20"))
    if picture:
        screenshot(toren, picture.replace(".png", "-undo-list.png"))
    toren.click(row(toren, "As it was"))
    toren.key("ret")
    toren.wait(lambda nodes: any(n.name.startswith("Go back to how it was") for n in nodes))
    toren.key("ret")
    toren.wait(lambda nodes: any(n.startswith("wallpaper.png") and "Your own" in n for n in rows(nodes)))
    print("Files: every change of the system is undone at once")


def change_wallpaper(iso, picture):
    """A wallpaper of the user's is on the desktop from its next start, and one that is no picture is not."""
    with tempfile.TemporaryDirectory() as directory:
        disk = os.path.join(directory, "toren.raw")
        with open(disk, "wb") as image:
            # Larger than the system's own: the memory for it follows the picture.
            image.write(beside_toren({"RED.PNG": png(RED, 3840, 2160), "BLUE.PNG": png(BLUE, 512, 2048)}))
        with Toren(iso, disk=disk) as toren:
            command(toren, "mkdir /user")
            for name in ("red.png", "blue.png"):
                foreign_copy(toren, name.upper(), f"/user/{name}")
            command(toren, f"write /user/text.png {TEXT}")
            toren.launch("files", timeout=120)
            toren.home()
            assert share(toren, RED) < 0.01
            replace_system_file(toren, "red.png", "wallpaper.png")
            toren.click(toren.find("Button", "Lock now"))
            toren.wait(lambda nodes: any(n.name == "Change system files…" for n in nodes))
            place(toren, "Home")
            replace_system_file(toren, "blue.png", "logo.png")
        with Toren(iso, disk=disk) as toren:
            desktop(toren)
            red, blue = share(toren, RED), share(toren, BLUE)
            assert red > 0.8, f"the wallpaper is not the user's: {red}"
            assert blue > 0.004, f"the logo is not the user's: {blue}"
            if picture:
                screenshot(toren, picture.replace(".png", "-wallpaper.png"))
            # A minute, and time for the message to the file service.
            until = time.monotonic() + 70
            while time.monotonic() < until:
                toren.pump()
        # That one worked. Then one fails, one is turned off by the user, and two fail.
        for start in ("fails", "off", "fails", "fails again"):
            with Toren(iso, disk=disk) as toren:
                desktop(toren)
                assert share(toren, RED) > 0.8, f"left out too early, before the start that {start}"
                if start == "off":
                    toren.shell("shutdown")
                    toren.wait_serial(b"Files: saved, file service stopped", timeout=30)
        with Toren(iso, disk=disk) as toren:
            desktop(toren)
            assert share(toren, RED) + share(toren, BLUE) < 0.01, "pictures that failed twice are used"
            toren.wait_serial(b"gui-desktop: the user's system files are left out", timeout=30)
            assert b"tfs-server: the desktop did not last a minute" in toren.transcript
            left_out(toren, picture)
            print("Desktop: a wallpaper is left out after two failed starts, until the user asks for it")
            replace_system_file(toren, "text.png", "wallpaper.png")
        with Toren(iso, disk=disk) as toren:
            desktop(toren)
            assert b"Your own wallpaper cannot be used (size)" in toren.transcript
            assert share(toren, RED) + share(toren, BLUE) < 0.001
            undo_all(toren, picture)
    print("Desktop: a wallpaper and a logo of the user's are used from the next start, a file that is none is not")


# What a program linked here loads, and where a runtime has it.
LIBRARIES = {"LOADER.BIN": ("/lib64/ld-linux-x86-64.so.2", "lib64/ld-linux-x86-64.so.2"),
             "LIBC.BIN": ("/lib/x86_64-linux-gnu/libc.so.6", "lib/libc.so.6"),
             "LIBGCC.BIN": ("/lib/x86_64-linux-gnu/libgcc_s.so.1", "lib/libgcc_s.so.1")}
RUNTIME = "/apps/runtimes/org.freedesktop.Platform/25.08/1/files"


def linux_program(folder, source, kind="musl"):
    """A Linux program from linux/tests/programs: static with `musl`, with this computer's libraries with `gnu`."""
    out = os.path.join(folder, f"{source}-{kind}")
    subprocess.run(["rustc", "--edition=2024", "-O", "--target", f"x86_64-unknown-linux-{kind}", "-C", "strip=symbols",
                    "-o", out, os.path.join(ROOT, "linux/tests/programs", f"{source}.rs")], check=True)
    with open(out, "rb") as program:
        return program.read()


def wait_line(toren, text, mark, timeout=60):
    deadline = time.monotonic() + timeout
    while text.encode() not in toren.transcript[mark:]:
        if time.monotonic() > deadline:
            raise TimeoutError(f"no {text!r}: {bytes(toren.transcript[mark:])[-2000:]!r}")
        toren.pump()


def foreign_copy(toren, source, target):
    """Copy a file from the FAT partition."""
    said = command(toren, f"foreign copy 1 /{source} {target}")
    assert f"read back) to {target}" in said, said


def ask_start(toren, name, answer=("tab", "tab", "ret"), picture=None, double=False):
    """Choose the command that starts the file `name`, and answer the powerbox. Where the transcript was then.

    `double`: with a double click, which asks only for a Windows program."""
    if double:
        toren.click(row(toren, name))
        toren.click(row(toren, name))
    else:
        toren.click(row(toren, name), button="right")
        toren.wait_for("MenuItem", "Start locked in…")
        toren.click(toren.find("MenuItem", "Start locked in…"))
    time.sleep(3)
    if picture:
        screenshot(toren, picture.replace(".png", "-start.png"))
    mark = len(toren.transcript)
    for key in answer:
        toren.key(key)
    return mark


def start_program(iso, picture):
    """A program from a file starts after a yes, locked in, and says so in its title."""
    with tempfile.TemporaryDirectory() as directory:
        disk = os.path.join(directory, "toren.raw")
        with open(disk, "wb") as image:
            files = {"ALONE.BIN": linux_program(directory, "alone"), "WINDOW.BIN": linux_program(directory, "window"),
                     "LINKED.BIN": linux_program(directory, "alone", "gnu")}
            for name, (path, _) in LIBRARIES.items():
                with open(path, "rb") as library:
                    files[name] = library.read()
            image.write(beside_toren(files))
        with Toren(iso, disk=disk) as toren:
            command(toren, "mkdir /user")
            foreign_copy(toren, "ALONE.BIN", "/user/setup.exe")
            for name in ("alone", "linked", "window"):
                foreign_copy(toren, f"{name.upper()}.BIN", f"/user/{name}")
            command(toren, f"write /user/text {TEXT}")
            # A runtime, as it comes with an app. Before Files runs, whose traces could cut the lines waited for.
            parts = RUNTIME.split("/")
            folders = ["/".join(parts[:end]) for end in range(2, len(parts) + 1)]
            for folder in (*folders, f"{RUNTIME}/lib", f"{RUNTIME}/lib64"):
                command(toren, f"mkdir {folder}")
            for name, (_, path) in LIBRARIES.items():
                foreign_copy(toren, name, f"{RUNTIME}/{path}")
            toren.launch("files", timeout=120)
            toren.home()
            wait_rows(toren, "Desktop", "alone", "linked", "setup.exe", "text", "window")
            # Enter alone starts nothing, nor does Cancel.
            for answer in (("ret", "esc"), ("tab", "ret")):
                mark = ask_start(toren, "alone", answer, picture)
                time.sleep(5)
                toren.pump()
                assert b"alone: " not in toren.transcript[mark:], "it started without a yes"
            # Twice: the second one finds nothing that the first one saved.
            for _ in range(2):
                mark = ask_start(toren, "alone")
                wait_line(toren, "alone: done mine", mark)
                said = bytes(toren.transcript[mark:]).decode(errors="replace")
                assert "alone: from before: nothing" in said, said
                assert "FILES" not in said and "CONNECTED" not in said, said
            # A double click on a Windows program asks too, and without Wine nothing starts.
            mark = ask_start(toren, "setup.exe", double=True)
            wait_line(toren, "gui-apps: an installed app did not start", mark)
            # This one takes its libraries from the runtime.
            mark = ask_start(toren, "linked")
            wait_line(toren, "alone: done mine", mark)
            said = bytes(toren.transcript[mark:]).decode(errors="replace")
            assert "FILES" not in said and "CONNECTED" not in said, said
            # The newest runtime has nothing in it now.
            command(toren, f"mkdir {os.path.dirname(os.path.dirname(os.path.dirname(RUNTIME)))}/26.08")
            for name in ("text", "linked"):
                mark = ask_start(toren, name)
                wait_line(toren, "gui-apps: an installed app did not start", mark)
            assert share(toren, GREEN) < 0.001
            ask_start(toren, "window")
            until = time.monotonic() + 60
            while share(toren, GREEN) < 0.005:
                assert time.monotonic() < until, "no window of the program"
                time.sleep(1)
            if picture:
                screenshot(toren, picture.replace(".png", "-started.png"))
    print("Files: a program from a file starts after a yes, with no network and none of the user's files")


def title_bar(toren):
    """The title bar that Files draws itself moves, maximizes, minimizes and closes the window (ADR-0070)."""
    def size(nodes):
        return nodes[0].width, nodes[0].height

    def press():
        # Beside the menu, where nothing takes the press.
        toren.point(toren.find("Button", "Menu").x - 20, 20)
        toren.button(True)

    def on_screen():
        """Whether the window's title bar is where it was: its close button is brighter than any wallpaper there."""
        close = toren.find("Button", "Close")
        x, y = toren.content[0] + close.x + 17, toren.content[1] + 20
        width, pixels = toren.picture()
        at = 3 * (y * width + x)
        return min(pixels[at:at + 3]) > 200

    def wait(check, what):
        limit = time.monotonic() + 10
        while not check():
            if time.monotonic() > limit:
                raise TimeoutError(what)
            time.sleep(0.2)

    def click(name):
        # The tree from before may still show the button by its other name.
        toren.wait_for("Button", name)
        toren.click(toren.find("Button", name))

    place(toren, "Home")
    normal = size(toren.tree())
    press()
    toren.move(120, 60)
    toren.button(False)
    left, top = toren.content
    toren.content = left + 120, top + 60
    place(toren, "Music")
    toren.wait(lambda nodes: not rows(nodes))
    time.sleep(1)  # Not half of a double click.

    press()
    toren.button(False)
    press()
    toren.button(False)
    toren.wait(lambda nodes: size(nodes)[0] > normal[0] and any(n.name == "Restore" for n in nodes))
    whole = toren.content
    toren.content = 0, 40
    click("Restore")
    toren.wait(lambda nodes: size(nodes) == normal and any(n.name == "Maximize" for n in nodes))
    toren.content = whole

    wait(on_screen, "the window is not back where it was")
    click("Minimize")
    wait(lambda: not on_screen(), "the window is not minimized")
    # Its place in the dock, beside the terminal's, on the screen of 1280 x 800.
    x, y = toren.cursor
    toren.move(657 - x, 779 - y)
    toren.button(True)
    toren.button(False)
    wait(on_screen, "the dock does not bring the window back")
    click("Close")
    wait(lambda: not on_screen(), "the window is not closed")
    print("Files: its own title bar moves, maximizes, restores, minimizes and closes the window")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("iso")
    parser.add_argument("--screenshot")
    args = parser.parse_args()
    with Toren(args.iso) as toren:
        for line in ("mkdir /user", "mkdir /user/Documents", "mkdir /user/Documents/old",
                     f"write /user/Documents/old/a.txt {TEXT}", f"write /user/notes.txt {TEXT}"):
            command(toren, line)
        toren.launch("files", timeout=120)
        wait_rows(toren, "Desktop", "Documents", "notes.txt")
        print("Files: the home shows the user's files, and no settings or app data")
        width, pixels = toren.picture()
        window = b"".join(pixels[(y * width + 40) * 3:(y * width + 220) * 3]
                          for y in range(240, 620))
        sidebar = {window[i:i + 3] for i in range(0, len(window), 3)}
        assert ACCENT in sidebar and GOLD not in sidebar, "Files has the system's colours"
        print("Files: the icons have the theme's accent, not the system's gold")

        toren.home()
        toren.click(row(toren, "Documents"))
        toren.click(row(toren, "Documents"))
        wait_rows(toren, "old")
        toren.key("backspace")
        wait_rows(toren, "Desktop", "Documents", "notes.txt")
        print("Files: a double click opens a folder, and Backspace goes back up")

        toren.key("ctrl", "shift", "n")
        type_name(toren, "abc")
        toren.key("ret")
        wait_rows(toren, "abc", "Desktop", "Documents", "notes.txt")
        toren.key("end")
        toren.key("ctrl", "c")
        toren.key("ctrl", "v")
        wait_rows(toren, "abc", "Desktop", "Documents", "notes (2).txt", "notes.txt")
        if args.screenshot:
            toren.key("home")
            toren.key("down")
            screenshot(toren, args.screenshot)
            toren.key("end")
        toren.key("up")
        toren.key("f2")
        for _ in range(len("notes (2).txt")):
            toren.key("backspace")
        type_name(toren, "b.txt")
        toren.key("ret")
        wait_rows(toren, "abc", "Desktop", "Documents", "b.txt", "notes.txt")
        toren.key("ctrl", "x")
        toren.key("home")
        toren.key("ret")
        toren.wait(lambda nodes: not rows(nodes))
        toren.key("ctrl", "v")
        wait_rows(toren, "b.txt")
        if TEXT not in command(toren, "cat /user/abc/b.txt"):
            raise AssertionError("the moved copy does not hold the file's bytes")
        print("Files: a copy, a new name and a move reach the file service")

        toren.key("backspace")
        wait_rows(toren, "abc", "Desktop", "Documents", "notes.txt")
        toren.key("down")
        toren.key("down")
        toren.key("shift", "delete")
        toren.wait(lambda nodes: any("everything in it" in n.name for n in nodes))
        toren.click(toren.find("Button", "Cancel"))
        # Or the next wait sees this question's tree, not the new one's.
        toren.wait_for("Status", "4 items")
        toren.key("shift", "delete")
        toren.wait(lambda nodes: any("everything in it" in n.name for n in nodes))
        toren.click(toren.find("Button", "Delete for good"))
        wait_rows(toren, "abc", "Desktop", "notes.txt")
        if TEXT in command(toren, "cat /user/Documents/old/a.txt"):
            raise AssertionError("the folder's file is still there")
        print("Files: Shift+Delete asks, and takes everything in the folder")

        toren.click(row(toren, "abc"))
        toren.key("delete")
        wait_rows(toren, "Desktop", "notes.txt")
        if TEXT in command(toren, "cat /user/abc/b.txt"):
            raise AssertionError("the removed file is still there")
        place(toren, "Trash")
        wait_rows(toren, "abc")
        if args.screenshot:
            toren.click(row(toren, "abc"))
            screenshot(toren, args.screenshot.replace(".png", "-trash.png"))
        toren.click(row(toren, "abc"))
        toren.click(toren.find("Button", "Restore"))
        toren.wait_for("Status", "“abc” is back in Home.")
        if TEXT not in command(toren, "cat /user/abc/b.txt"):
            raise AssertionError("the restored folder lost its file")
        place(toren, "Home")
        wait_rows(toren, "abc", "Desktop", "notes.txt")
        # The menu of a row, and the button that has every command.
        toren.click(row(toren, "abc"), button="right")
        toren.wait_for("MenuItem", "Delete")
        if args.screenshot:
            screenshot(toren, args.screenshot.replace(".png", "-menu.png"))
        toren.click(toren.find("MenuItem", "Delete"))
        toren.wait_for("Status", "“abc” is in the Trash.")
        toren.click(row(toren, "notes.txt"))
        toren.click(toren.find("Button", "Menu"))
        toren.wait_for("MenuItem", "New folder")
        if args.screenshot:
            screenshot(toren, args.screenshot.replace(".png", "-menu-button.png"))
        toren.click(toren.find("MenuItem", "Delete"))
        toren.wait_for("Status", "“notes.txt” is in the Trash.")
        place(toren, "Trash")
        wait_rows(toren, "abc", "notes.txt")
        toren.click(toren.find("Button", "Empty the Trash"))
        toren.wait_for("Status", "Delete all 2 things in the Trash for good?")
        # The last one: the command above the list has the same name.
        toren.click([n for n in toren.tree() if n.name == "Delete for good"][-1])
        toren.wait_for("Status", "The Trash is empty.")
        print("Files: the trash keeps a folder, gives it back and is emptied")

        place(toren, "Pictures")
        toren.wait(lambda nodes: not rows(nodes))
        if "Pictures" not in command(toren, "ls /user"):
            raise AssertionError("Pictures was not made")
        print("Files: a place is made when it is first opened")

        command(toren, "mkdir /tools")
        command(toren, f"write /tools/a.bin {TEXT}")
        place(toren, "System")
        toren.wait(lambda nodes: any(n.startswith("tools") for n in rows(nodes)))
        top = rows(toren.tree())
        for name in ("readme.txt", "tools", "user"):
            if not any(shown.startswith(name) for shown in top):
                raise AssertionError(f"{name} is not in {top}")
        if args.screenshot:
            screenshot(toren, args.screenshot.replace(".png", "-system.png"))
        toren.click(row(toren, "tools"))
        for keys in (("delete",), ("shift", "delete"), ("f2",), ("ctrl", "x"), ("ctrl", "shift", "n")):
            toren.key(*keys)
            toren.wait_for("Status", "You can look at the system here, but not change it.")
        toren.key("ret")
        wait_rows(toren, "a.bin")
        toren.key("home")
        toren.key("ret")
        toren.wait_for("Status", "No app can open “a.bin” yet.")
        toren.key("backspace")
        toren.wait(lambda nodes: any(n.startswith("user") for n in rows(nodes)))
        # The home in it opens as the home: `ls` lists the trash and the apps' data here, Files does not.
        toren.click(row(toren, "user"))
        toren.key("ret")
        wait_rows(toren, "Desktop", "Pictures")
        print("Files: System shows the volume, and changes nothing")

        change_system_file(toren, args.screenshot)
        open_app_data(toren)

        command(toren, "cd /tools", "/tools")
        if TEXT not in command(toren, "cat a.bin", "/tools"):
            raise AssertionError("a path does not start in the shell's folder")
        if "a.bin" not in command(toren, "ls ../tools", "/tools"):
            raise AssertionError("ls does not follow ..")
        command(toren, "cd /tools/a.bin", "/tools")
        command(toren, "cd gone", "/tools")
        command(toren, "cd", "/user")
        command(toren, "cd ..")
        print("Shell: cd goes to a folder, and commands start there")
        title_bar(toren)
    start_program(args.iso, args.screenshot)
    change_wallpaper(args.iso, args.screenshot)


if __name__ == "__main__":
    sys.exit(main())

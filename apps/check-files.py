#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Use the file manager as a user does, on the real file service.

Needs an ISO built with `make iso APP_FEATURES=files/test-trace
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
   good.
7. A place that did not exist is made when it is clicked.
8. The place System shows the volume from its root, and nothing in
   it can be changed. The home in it opens as the home.
9. A file in /system/assets is replaced after a yes behind Ctrl+Alt+Del, and
   the original comes back.
10. The shell walks into a folder with `cd`, and its commands start there.

Usage: check-files.py ISO [--screenshot PNG]
"""
import argparse
import os
import subprocess
import sys
import tempfile
import time

from toren_qemu import Toren

TEXT = "the same bytes"
# Rows in the sidebar, which come before the open folder's in the tree.
PLACES = 9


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


def change_system_file(toren, picture):
    """From the home: replace the logo with a file of the user's, and go back to the original."""
    command(toren, f"write /user/mine.png {TEXT}")
    toren.key("f5")
    toren.wait(lambda nodes: any(n.startswith("mine.png") for n in rows(nodes)))
    toren.click(row(toren, "mine.png"))
    toren.key("ctrl", "c")
    toren.wait_for("Status", "“mine.png” is copied when you paste it.")
    place(toren, "System")
    toren.wait(lambda nodes: any(n.startswith("system") for n in rows(nodes)))
    for name, inside in (("system", "assets"), ("assets", "logo.png")):
        toren.click(row(toren, name))
        toren.key("ret")
        toren.wait(lambda nodes: any(n.startswith(inside) for n in rows(nodes)))
    toren.click(toren.find("Button", "Change system files…"))
    toren.wait(lambda nodes: any(n.name.startswith("Press Ctrl+Alt+Del") for n in nodes))
    toren.key("ctrl", "alt", "delete")
    time.sleep(3)
    if picture:
        screenshot(toren, picture.replace(".png", "-unlock.png"))
    toren.key("ret")
    toren.wait(lambda nodes: any(n.name.startswith("Unlocked for 10 more min.") for n in nodes))
    toren.click(row(toren, "logo.png"))
    toren.click(toren.find("Button", "Replace"))
    toren.wait(lambda nodes: any("is now your own file" in n.name for n in nodes))
    if TEXT not in command(toren, "cat /system/assets/logo.png"):
        raise AssertionError("the user's file is not shown")
    if picture:
        screenshot(toren, picture.replace(".png", "-changed.png"))
    toren.click(toren.find("Button", "Restore the original"))
    toren.wait_for("Status", "“logo.png” is the original again.")
    if TEXT in command(toren, "cat /system/assets/logo.png"):
        raise AssertionError("the original is not back")
    toren.click(toren.find("Button", "Lock now"))
    toren.wait(lambda nodes: any(n.name == "Change system files…" for n in nodes))
    print("Files: a system file is replaced after an unlock, and its original comes back")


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
        wait_rows(toren, "Documents", "notes.txt")
        print("Files: the home shows the user's files, and no settings or app data")

        toren.home()
        toren.click(row(toren, "Documents"))
        toren.click(row(toren, "Documents"))
        wait_rows(toren, "old")
        toren.key("backspace")
        wait_rows(toren, "Documents", "notes.txt")
        print("Files: a double click opens a folder, and Backspace goes back up")

        toren.key("ctrl", "shift", "n")
        type_name(toren, "abc")
        toren.key("ret")
        wait_rows(toren, "abc", "Documents", "notes.txt")
        toren.key("end")
        toren.key("ctrl", "c")
        toren.key("ctrl", "v")
        wait_rows(toren, "abc", "Documents", "notes (2).txt", "notes.txt")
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
        wait_rows(toren, "abc", "Documents", "b.txt", "notes.txt")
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
        wait_rows(toren, "abc", "Documents", "notes.txt")
        toren.key("down")
        toren.key("shift", "delete")
        toren.wait(lambda nodes: any("everything in it" in n.name for n in nodes))
        toren.click(toren.find("Button", "Cancel"))
        # Or the next wait sees this question's tree, not the new one's.
        toren.wait_for("Status", "3 items")
        toren.key("shift", "delete")
        toren.wait(lambda nodes: any("everything in it" in n.name for n in nodes))
        toren.click(toren.find("Button", "Delete for good"))
        wait_rows(toren, "abc", "notes.txt")
        if TEXT in command(toren, "cat /user/Documents/old/a.txt"):
            raise AssertionError("the folder's file is still there")
        print("Files: Shift+Delete asks, and takes everything in the folder")

        toren.click(row(toren, "abc"))
        toren.key("delete")
        wait_rows(toren, "notes.txt")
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
        wait_rows(toren, "abc", "notes.txt")
        for name in ("abc", "notes.txt"):
            toren.click(row(toren, name))
            toren.click(toren.find("Button", "Delete"))
            toren.wait_for("Status", f"“{name}” is in the Trash.")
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
        wait_rows(toren, "Pictures")
        print("Files: System shows the volume, and changes nothing")

        change_system_file(toren, args.screenshot)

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


if __name__ == "__main__":
    sys.exit(main())

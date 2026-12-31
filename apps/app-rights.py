#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO with an installed Linux app, and change what it may do on its permissions page while it runs
(ADR-0065, "What an app may do").

Needs an ISO built with `make iso USER_FEATURES=gui-control-server/test-menu-trace APP_FEATURES=powerbox/test-trace`.
The app (linux/tests/programs/rights.rs) has a window and all the time tries to reach two servers, which are this script
(own_network.py): 192.0.2.7 counts as the internet, and 10.0.2.2 is an address of a home network.

1. At its first start the app reaches the internet. Its first try to reach the home network waits while the user is asked, and
   succeeds with the button "Allow".
2. The padlock beside the dock opens its page, which has a switch for each. Without them the app loses the connections that it has
   and gets no new ones. None of it needs a new start.
   The same goes for all of the user's files, which are off at first. Then a file that the app has open says nothing more, the
   memory of one that it has mapped is gone, and
   with them it still finds neither the settings nor what other apps keep.
3. After a restart of Toren the app starts with what the user chose, and nobody is asked again. Both come back with their switches.
4. The list of all apps, from the Settings group of the menu, says what the app may do, and changes it there too. The page "App permissions" of the Settings app opens the same list.

Usage: app-rights.py ISO [PICTURE [PICTURE-OF-THE-LIST [PICTURE-OF-SETTINGS]]]
"""
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps")]
from own_network import INSIDE, in_own_network  # noqa: E402
from toren_qemu import Toren  # noqa: E402

NETWORK = ("-device", "qemu-xhci,id=xhci", "-netdev", "user,id=net0", "-device", "usb-net,netdev=net0,bus=xhci.0")
APP = "org.example.rights"
INTERNET, HOME = "May use the internet", "May reach other devices on your home network"
FILES = "May use all your files: see, change and delete them"
METADATA = f"""[Application]
name={APP}
runtime=org.example.Platform/x86_64/1
command=rights

[Context]
shared=network;
sockets=wayland;pulseaudio;
filesystems=home;
"""


def make_disk(folder):
    """A disk with the app on it, as the library leaves it."""
    apps, empty, pool = folder / "apps", folder / "empty", folder / "pool.raw"
    app = apps / "linux" / APP / "1"
    (app / "files/bin").mkdir(parents=True)
    (apps / "runtimes/org.example.Platform/1/1/files").mkdir(parents=True)
    empty.mkdir()
    (app / "metadata").write_text(METADATA)
    for program in ("rights", "window"):
        subprocess.run(["rustc", "--edition=2024", "-O", "--target", "x86_64-unknown-linux-musl", "-C", "strip=symbols",
                        "-o", app / "files/bin" / program, ROOT / f"linux/tests/programs/{program}.rs"], check=True)
    own = {"TFS_LINUX_APPS": apps, "TFS_LINUX_FOLDER": empty, "TFS_LINUX_POOL": pool, "TFS_LINUX_BLOCKS": "32768"}
    subprocess.run(["cargo", "test", "--locked", "--quiet", "--release", "--manifest-path", ROOT / "user/Cargo.toml",
                    "-p", "tfs-server", "write_linux_test_pool", "--", "--ignored"],
                   env=os.environ | {name: str(value) for name, value in own.items()}, check=True,
                   stdout=subprocess.DEVNULL)
    disk = folder / "disk.raw"
    subprocess.run([sys.executable, "-I", ROOT / "tests/gpt_disk.py", "sealed", disk, pool], check=True)
    pool.unlink()
    return disk


class Quiet(BaseHTTPRequestHandler):
    """Keeps a connection, and says nothing on it."""

    def log_message(self, *_):
        pass


class Session:
    def __init__(self, toren, letter=False):
        self.toren = toren
        if letter:
            toren.shell("mkdir /user/Documents")
            toren.shell("write /user/Documents/letter.txt hello")
        toren.wait_serial(b"net-service: online as", 120)
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", 90)
        # The menu opens on the terminal. The installed apps are the group below, and this is the only one.
        for key in ("meta_l", "left", "down", "right"):
            mark = len(toren.transcript)
            toren.key(key)
            toren.wait_menu(after=mark)
        assert toren.menu_line().endswith(f"app:{APP}"), toren.menu_line()
        self.start = self.mark = len(toren.transcript)
        toren.key("ret")
        toren.app = "powerbox"

    def says(self, *lines, timeout=60):
        """Wait until the app has said all of it since the last call."""
        until = time.monotonic() + timeout
        wanted = [f"rights: {line}".encode() for line in lines]
        while not all(line in (new := self.toren.transcript[self.mark:]) for line in wanted):
            assert b"an installed app did not start" not in new
            if time.monotonic() > until:
                raise TimeoutError(f"the app did not say {lines}")
            self.toren.pump()

    def open_page(self):
        """By the padlock."""
        toren, until = self.toren, time.monotonic() + 60
        while not (found := [line.split() for line in bytes(toren.transcript[self.start:]).split(b"\n")[:-1]
                             if line.startswith(b"gui-permissions: ") and b"none" not in line]):
            assert time.monotonic() < until, "no padlock for the app"
            toren.pump()
        x, y = map(int, found[-1][1:3])
        toren.home()
        toren.move(x, y)
        mark = len(toren.transcript)
        toren.button(True)
        toren.button(False)
        nodes = toren.wait(lambda nodes: any(n.name == INTERNET for n in nodes), after=mark)
        # A new system dialog hears nothing at first (GUI-171).
        time.sleep(1)
        return nodes

    def has(self, name):
        node = next(n for n in self.toren.tree() if n.name == name and n.role != "Label")
        return "checked" in node.flags

    def focus(self, name):
        """With the keyboard."""
        toren = self.toren
        for _ in range(20):
            before = toren.focused()
            if before and before.name == name:
                break
            toren.key("tab")
            toren.wait(lambda _, before=before: (now := toren.focused()) and now != before)

    def press(self, name):
        """With the keyboard."""
        self.focus(name)
        self.mark = len(self.toren.transcript)
        self.toren.key("spc")

    def turn(self, name, on):
        """Then the switch has the new state."""
        assert self.has(name) != on, f"{name} is {'on' if on else 'off'} already"
        self.press(name)
        self.toren.wait(lambda _: self.has(name) == on)

    def open_list(self):
        """The last entry of the Settings group, which is the fourth with an installed app."""
        toren = self.toren
        for key in ("meta_l", "left", "down", "down", "down", "right", "down", "down", "down"):
            mark = len(toren.transcript)
            toren.key(key)
            toren.wait_menu(after=mark)
        mark = len(toren.transcript)
        toren.key("ret")
        toren.wait(lambda nodes: nodes[0].name == "App permissions", after=mark)
        time.sleep(1)

    def open_list_from_settings(self, picture=None):
        """The first entry of that group opens the Settings app."""
        toren = self.toren
        for key in ("meta_l", "left", "down", "down", "down", "right"):
            mark = len(toren.transcript)
            toren.key(key)
            toren.wait_menu(after=mark)
        toren.app = "settings"
        mark = len(toren.transcript)
        toren.key("ret")
        toren.wait(lambda nodes: any(n.name == "App permissions" for n in nodes), after=mark, timeout=60)
        pages = [n.name for n in toren.tree() if n.role == "ListItem" and n.x == 0]
        self.focus("Pages")
        # That entry of the menu begins on a page further down.
        begun = next(n.name for n in toren.tree() if n.role == "ListItem" and "selected" in n.flags)
        for name in pages[pages.index(begun) + 1:pages.index("App permissions") + 1]:
            toren.key("down")
            toren.wait_for("ListItem", name, "selected")
        self.focus("Show all apps")
        if picture:
            toren.qmp("screendump", {"filename": os.path.abspath(picture), "format": "png"})
        toren.app = "powerbox"
        mark = len(toren.transcript)
        toren.key("ret")
        toren.wait(lambda nodes: nodes[0].name == "App permissions", after=mark)
        time.sleep(1)

    def row(self):
        """What the list says of the app."""
        # An app without a desktop file is called by the last part of its id.
        start = APP.rsplit(".", 1)[1] + ", "
        return next((n.name.removeprefix(start) for n in self.toren.tree()
                     if n.role == "ListItem" and n.name.startswith(start)), None)

    def to_last_row(self):
        """From the first button to the list, and to its last row, the app's. The list has more rows than it shows."""
        self.toren.tab_to(lambda node: node.role.startswith("List"))
        self.toren.key("end")
        self.toren.wait(lambda _: self.row())

    def change(self, button, now):
        """The button for the row that is chosen. Then the row says `now`."""
        self.press(button)
        self.toren.wait(lambda _: self.row() == now)

    def is_asked(self):
        """The question about the home network is there. The app has no answer yet."""
        toren = self.toren
        toren.wait(lambda nodes: any(n.name == "Allow" for n in nodes), after=self.mark)
        assert b"rights: home" not in toren.transcript[self.mark:]
        # A new system dialog hears nothing at first (GUI-171).
        time.sleep(1)


def check(iso, disk, picture=None, list_picture=None, settings_picture=None):
    server = ThreadingHTTPServer(("0.0.0.0", 80), Quiet)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with Toren(iso, disk=disk, devices=NETWORK) as toren:
        app = Session(toren, letter=True)
        app.says("files no", "internet yes")
        app.is_asked()
        if picture:
            toren.qmp("screendump", {"filename": os.path.abspath(picture), "format": "png"})
        app.press("Allow")
        app.says("home yes")
        assert b"rights: home no" not in toren.transcript[app.mark:]
        print("app rights: the first try to reach the home network waits for the user's yes")
        app.open_page()
        assert app.has(INTERNET) and app.has(HOME)
        assert not app.has(FILES)
        app.turn(FILES, True)
        app.says("files yes", "files mapped")
        app.turn(FILES, False)
        app.says("files lost", "files no", "files unmapped")
        app.turn(FILES, True)
        app.says("files yes")
        assert b"files too many" not in toren.transcript
        print("app rights: with a switch the app has the user's files at once, and loses them at once")
        app.turn(INTERNET, False)
        app.says("internet lost", "internet no")
        print("app rights: without the internet the app loses its connection at once")
        app.turn(HOME, False)
        app.says("home lost", "home no")
        print("app rights: and the same without the home network")
        # The disk has it before QEMU is stopped.
        toren.shell("sync")
        time.sleep(3)
    with Toren(iso, disk=disk, devices=NETWORK) as toren:
        app = Session(toren)
        # A question would hold up the second one.
        app.says("internet no", "home no", "files yes")
        app.open_page()
        assert app.has(FILES) and not app.has(HOME) and not app.has(INTERNET)
        print("app rights: a new start of Toren keeps what the user chose, and does not ask again")
        app.turn(HOME, True)
        app.says("home yes")
        app.turn(INTERNET, True)
        app.says("internet yes")
        print("app rights: both come back at once")
        app.press("Close")
        app.open_list()
        app.to_last_row()
        assert app.row() == "Internet, Home network, Sound, All my files", app.row()
        if list_picture:
            toren.qmp("screendump", {"filename": os.path.abspath(list_picture), "format": "png"})
        app.press("Internet")
        toren.wait(lambda _: app.row() == "Allowed")
        app.to_last_row()
        toren.wait(lambda nodes: any(n.name == "Don’t allow" and "disabled" not in n.flags for n in nodes))
        app.change("Don’t allow", "Not allowed")
        app.says("internet lost", "internet no")
        app.change("Allow", "Allowed")
        app.says("internet yes")
        print("app rights: the list of all apps says what it may do, and changes it at once")
        app.press("Close")
        app.open_list_from_settings(settings_picture)
        app.to_last_row()
        assert app.row() == "Internet, Home network, Sound, All my files", app.row()
        print("app rights: the Settings app opens the same list")


def main():
    if sys.argv[1:2] == [INSIDE]:
        return in_own_network(check)
    if len(sys.argv) not in (2, 3, 4, 5):
        sys.exit(__doc__)
    folder = Path(tempfile.mkdtemp(prefix="toren-app-rights-"))
    try:
        sys.argv.insert(2, str(make_disk(folder)))
        return in_own_network(check)
    finally:
        shutil.rmtree(folder)


if __name__ == "__main__":
    sys.exit(main())

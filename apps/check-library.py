#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO with a USB network adapter, and install and remove an app in the app library, on a disk.

The package service is built with `packages/test-service`: it asks http://192.0.2.7, which is nobody's address and counts as
the internet, and trusts the key of the repository in user/toren-flatpak/tests. This script is that server
(own_network.py).

1. The window fetches the list and the apps' pictures by itself. A search finds the app by a word of its description, and the server hears nothing
   of it.
2. The page says who publishes the app and what it asks for. The server has not every file at first, so the app is not installed. The second
   time it is, and nothing that came the first time is fetched again.
3. After a restart the app is installed, and the list is shown without a question to the server. It starts from the Apps menu.
4. The server gets a newer version of the app. The window says so when the user updates the list, and fetches it. The app is
   removed.

Usage: check-library.py ISO [PICTURES]
"""
import os
import sys
import tempfile
import threading
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps")]
from own_network import SERVER, in_own_network  # noqa: E402
from toren_qemu import Toren  # noqa: E402

NETWORK = ("-device", "qemu-xhci,id=xhci", "-netdev", "user,id=net0", "-device", "usb-net,netdev=net0,bus=xhci.0")
APP = "Greeter, Says hello & goodbye"
# The app's picture is all in this colour (user/toren-flatpak/tests/make-repository.sh).
BLUE = bytes.fromhex("3465a4")


class Flathub(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    asked = []
    has_newer = False
    lacks_large_files = False

    def do_GET(self):
        self.asked.append(self.path)
        if self.lacks_large_files and self.path.endswith(".filez"):
            return self.send_error(503)
        super().do_GET()

    def translate_path(self, path):
        newer = super().translate_path(path.replace("/repository/", "/newer/", 1))
        return newer if self.has_newer and os.path.isfile(newer) else super().translate_path(path)

    def log_message(self, *_):
        pass


def serve():
    handler = partial(Flathub, directory=ROOT / "user/toren-flatpak/tests")
    server = ThreadingHTTPServer((SERVER, 80), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()


def shows(toren, *names, timeout=90):
    toren.wait(lambda nodes: {n.name for n in nodes} >= set(names), timeout=timeout)


def shows_icon(toren, timeout=60):
    until = time.monotonic() + timeout
    while toren.picture()[1].count(BLUE) < 500:
        assert time.monotonic() < until, "the app's picture is not in the window"
        time.sleep(1)


def click(toren, name):
    toren.home()
    toren.click(toren.find("Button", name))


def check(iso, pictures=None):
    serve()

    def picture(toren, name):
        if pictures:
            width, pixels = toren.picture()
            head = b"P6 %d %d 255\n" % (width, len(pixels) // width // 3)
            Path(pictures, f"library-{name}.ppm").write_bytes(head + pixels)

    with tempfile.TemporaryDirectory() as folder:
        disk = os.path.join(folder, "data.raw")
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("library")
            shows(toren, "Installed (0)", APP)
            assert Flathub.asked, "nobody asked for the list"
            shows_icon(toren)
            before = list(Flathub.asked)
            for letter in "goodbye":
                toren.key(letter)
            shows(toren, "Type to search: goodbye|", APP)
            picture(toren, "list")
            assert Flathub.asked == before, Flathub.asked[len(before):]
            print("library: the list came by itself, and the search asks nobody")
            toren.key("ret")
            shows(toren, "Greeter", "What it asks for")
            picture(toren, "page")
            Flathub.lacks_large_files = True
            click(toren, "Install")
            toren.wait(lambda nodes: any(n.name == "Install" for n in nodes) and Flathub.asked[-1].endswith(".filez"), timeout=90)
            picture(toren, "failed")
            came = [path for path in Flathub.asked[len(before):] if "/deltas/" in path and not path.endswith("superblock")]
            assert came, Flathub.asked[len(before):]
            Flathub.lacks_large_files = False
            again = len(Flathub.asked)
            click(toren, "Install")
            shows(toren, "Greeter is installed. You find it in the menu, under Installed.")
            picture(toren, "installed")
            assert not set(came) & set(Flathub.asked[again:]), Flathub.asked[again:]
            print("library: an installation that failed went on where it ended")
            toren.key("esc")
            shows(toren, "Installed (1)", f"{APP}, Installed")
            print("library: an app installed")
        before = list(Flathub.asked)
        with Toren(iso, disk=disk, devices=NETWORK) as toren:
            assert toren.pool == "mounted"
            toren.wait_serial(b"net-service: online as", 120)
            toren.launch("library")
            shows(toren, "Installed (1)", f"{APP}, Installed")
            shows_icon(toren)
            toren.key("ret")
            shows(toren, "What it runs on is there already.")
            assert Flathub.asked == before, Flathub.asked[len(before):]
            print("library: still there after a restart, without a question to anybody")
            toren.key("esc")
            # It asks for the user's files, so it gets a folder in Downloads.
            mark = toren.start_installed("org.example.Hello")
            toren.wait_serial(b"bytes from the bus: ", after=mark)
            print("library: the app starts from the menu")
            Flathub.has_newer = True
            click(toren, "Update the list")
            shows(toren, f"{APP}, Newer version")
            click(toren, "Installed (1)")
            shows(toren, "Newer versions: 1", "Update all")
            picture(toren, "newer")
            toren.key("ret")
            click(toren, "Update")
            shows(toren, "Greeter is updated. If it is open, start it again.")
            print("library: a newer version found and fetched")
            before = list(Flathub.asked)
            click(toren, "Remove")
            shows(toren, "Greeter is not installed.")
            toren.key("esc")
            shows(toren, "Installed (0)", "No apps are installed yet.")
            assert Flathub.asked == before, Flathub.asked[len(before):]
            print("library: removed without a question to anybody")


if __name__ == "__main__":
    sys.exit(in_own_network(check))

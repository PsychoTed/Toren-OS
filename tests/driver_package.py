#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Fetch a driver after the start, and have it drive its device (ADR-0071, section 3; docs/DRIVER_VM.md, "Driver packages").

    driver_package.py ISO_ROOT KERNEL LINUX RAMDISK WORK [--screenshots DIR]

ISO_ROOT is what `make iso` put together with `driver-service/test-service`, `gui-control-server/test-menu-trace`,
`settings/test-trace` and `install-toren/test-trace`, and KERNEL the one with `test-cases`, which takes a package for sound: QEMU has no card that the graphics
guest drives. LINUX and RAMDISK are the guest for sound, which is not in this system, only listed. This script is the server with
the releases (own_network.py), and WORK is a directory for the image and the disk. `make test-driver-package` does all of it.

1. Without a network it waits. With one, the desktop says that it fetches a driver, and it runs. Settings says so too.
2. The next start takes it from the disk, and asks nobody.
3. Turned off in Settings and with the files gone bad, it fetches nothing. Turned on, it does.
4. A file from the server that is not the listed one is not used.
5. The installer's box: it is ticked, and there because a device needs a driver. Unticked, the installed Toren fetches nothing.
6. A computer that stopped while the driver was started does not start it by itself. The user can.
"""
import argparse
import hashlib
import re
import shutil
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
from driver_vm_wifi_panel import pack  # noqa: E402
from own_network import SERVER, in_own_network  # noqa: E402
from toren_qemu import Toren  # noqa: E402

NAME = "driver-sound-test-1"
RUNS = f"drivers: {NAME} runs".encode()
FETCHES = f"drivers: fetches {NAME}".encode()
NOTICE = b"gui-notice: driver-fetched"
SWITCH = "Fetch drivers from GitHub"


class Releases(BaseHTTPRequestHandler):
    files = {}
    asked = []

    def do_GET(self):
        self.asked.append(self.path)
        # GitHub sends everybody on to another place.
        moved = next((name for name in self.files if self.path.endswith(f"/{name}")), None)
        if self.path.startswith("/releases/") and moved is not None:
            self.send_response(302)
            self.send_header("Location", f"http://{SERVER}/moved/{moved}")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        content = self.files.get(self.path.removeprefix("/moved/"))
        self.send_response(404 if content is None else 200)
        self.send_header("Content-Length", str(len(content or b"")))
        self.end_headers()
        self.wfile.write(content or b"")

    def log_message(self, *_):
        pass


def image(args):
    """The ordinary system with a list that has the package."""
    tree, iso = args.work / "iso", args.work / "toren.iso"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.copytree(args.root, tree)
    shutil.copy(args.kernel, tree / "boot/kernel")
    programs = tree / "boot/user"
    for file in programs.glob("driver-vm-*"):
        file.unlink()
    package = args.work / "package.txt"
    lines = [f"release {NAME}", "devices sound"]
    for what, path in (("linux", args.linux), ("ramdisk", args.ramdisk)):
        content = path.read_bytes()
        Releases.files[f"test-{what}"] = content
        lines.append(f"file {what} {len(content)} {hashlib.sha384(content).hexdigest()} test-{what}")
    package.write_text("\n".join(lines) + "\n")
    listed = subprocess.run(["sh", ROOT / "tools/driver-vm/package-list.sh", package], check=True, stdout=subprocess.PIPE)
    (programs / "driver-packages").write_bytes(listed.stdout)
    config = tree / "boot/limine/limine.conf"
    # The real entry of the installer, with this kernel.
    entry = config.read_text().split("\n//Install Toren OS\n", 1)[1].split("\n/", 1)[0].splitlines()
    entry = [line for line in entry if "boot/user/driver-vm-" not in line and "boot/user/vm-host" not in line]
    # `make iso` leaves it out without the guest for the network.
    entry.append("    module_path: boot():/boot/user/vm-host")
    config.write_text("\n".join(["timeout: 0", "", "/Install Toren OS", *entry]) + "\n")
    installer = args.work / "install.iso"
    pack(tree, installer)
    entry = ["timeout: 0", "", "/Toren OS (test)", "    protocol: limine", "    path: boot():/boot/kernel",
             "    kaslr: yes", "    cmdline: lang=en keymap=us"]
    entry += [f"    module_path: boot():/boot/user/{file.name}" for file in sorted(programs.iterdir()) if file.is_file()]
    config.write_text("\n".join(entry) + "\n")
    pack(tree, iso)
    return iso, installer


class Desktop(Toren):
    def __init__(self, iso, disk, network=True):
        devices = ["-cpu", "max,+svm,+npt", "-device", "intel-iommu,intremap=on",
                   "-device", "ich9-intel-hda,addr=0x1f.6", "-device", "hda-output,audiodev=ears", "-audiodev", "none,id=ears"]
        if network:
            devices += ["-device", "qemu-xhci,id=xhci", "-netdev", "user,id=net0", "-device", "usb-net,netdev=net0,bus=xhci.0"]
        # Without a disk there is nothing to keep a driver on.
        super().__init__(str(iso), disk=str(disk), memory="2G", devices=devices)

    def desktop(self):
        self.shell("session --desktop gui-control-server")
        self.wait_serial(b"gui-launcher: ready", timeout=120)

    def settings(self):
        self.open("settings")
        self.press("ListItem", "Drivers")
        return self

    def says(self, text, timeout=60):
        self.wait(lambda nodes: any(text in node.name for node in nodes), timeout=timeout)

    def press(self, role, name):
        self.home()
        self.click(self.find(role, name))


def never(toren, text, seconds):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        toren.pump()
    assert text not in toren.transcript, text


def without_network(toren, _picture):
    toren.desktop()
    toren.settings().says("when the computer has a network")
    never(toren, NOTICE, 1)
    print("driver package: without a network it waits for one")


def first(toren, picture):
    toren.desktop()
    toren.wait_serial(NOTICE, 120)
    noticed = time.monotonic()
    picture("notice")
    toren.wait_serial(RUNS, 120)
    said = bytes(toren.transcript)
    # The user has time to read it, and to turn it off.
    assert said.index(NOTICE) < said.index(FETCHES) < said.index(RUNS)
    assert time.monotonic() - noticed > 20
    assert len(Releases.asked) == 4, Releases.asked
    toren.settings().says("The driver is in use.")
    picture("runs")
    time.sleep(25)  # the mark of a start goes after 20 seconds
    toren.pump()
    print("driver package: the desktop says so, and the driver is fetched and runs")


def again(toren, picture):
    toren.desktop()
    toren.wait_serial(RUNS, 120)
    assert FETCHES not in toren.transcript and not Releases.asked, Releases.asked
    toren.settings().press("CheckBox", SWITCH)
    toren.wait(lambda nodes: any(n.name == SWITCH and "checked" not in n.flags for n in nodes))
    picture("off")
    time.sleep(25)
    toren.pump()
    print("driver package: the next start has it on the disk, and asks nobody")


def turned_off(toren, picture):
    toren.desktop()
    toren.settings().says("because you have turned that off")
    never(toren, FETCHES, 5)
    assert not Releases.asked, Releases.asked
    picture("turned-off")
    good = Releases.files["test-linux"]
    Releases.files["test-linux"] = good[:-1] + bytes([good[-1] ^ 1])
    toren.press("CheckBox", SWITCH)
    toren.says("is not the driver that this version of Toren knows")
    picture("wrong")
    never(toren, RUNS, 1)
    Releases.files["test-linux"] = good
    toren.press("Button", "Try again")
    toren.wait_serial(RUNS, 120)
    toren.says("The driver is in use.")
    assert NOTICE not in toren.transcript, "the user was asked"
    print("driver package: off is off, and a wrong file is not used")
    # And the computer stops here, right after the start.


def stopped(toren, picture):
    toren.desktop()
    toren.settings().says("right after this driver was started")
    picture("stopped")
    never(toren, RUNS, 5)
    toren.press("Button", "Try again")
    toren.wait_serial(RUNS, 120)
    toren.says("The driver is in use.")
    assert not Releases.asked, Releases.asked
    print("driver package: what stopped the computer waits for the user")


class Window(Desktop):
    """The installer, whose window is there by itself."""

    def wait_serial(self, text, timeout=60, after=0):
        # There is no shell.
        if text != b"toren:/>":
            super().wait_serial(text, timeout, after)

    def disk_pool(self, timeout=60):
        return "blank"


def install(toren, picture):
    toren.app = "install-toren"
    toren.placed(toren.wait(lambda nodes: any(n.name == "Language and place" for n in nodes), 180))
    for page in ("Language and place", "Network", "Devices"):
        toren.says(page)
        if page == "Devices":
            toren.says("Its driver is fetched later")
            picture("install-devices")
        toren.press("Button", "Next")
    toren.press("Button", "The whole disk")
    for _ in range(2):
        toren.press("Button", "Next")
    toren.says("Drivers for this computer")
    assert "checked" in toren.find("CheckBox", "Drivers for this computer").flags
    picture("install-box")
    toren.press("CheckBox", "Drivers for this computer")
    toren.press("Button", "Next")
    toren.press("Button", "Not encrypted")
    toren.press("Button", "Next")
    toren.says("type this code")
    code = next(n.name for n in toren.tree() if "type this code" in n.name)
    for letter in re.search(r": ([A-Z2-9]{4})$", code)[1].lower():
        toren.key(letter)
    toren.press("Button", "Install")
    toren.says("Toren is installed", 600)
    print("driver package: the installer has a box for drivers, because one is needed")


def installed(toren, _picture):
    toren.desktop()
    toren.settings().says("because you have turned that off")
    never(toren, NOTICE, 5)
    assert FETCHES not in toren.transcript and not Releases.asked, Releases.asked
    print("driver package: who unticked it in the installer gets nothing from GitHub")


def damage(disk, content):
    """The file on the disk goes bad: one wrong byte, wherever the pool has the block. It is not encrypted here."""
    raw = bytearray(disk.read_bytes())
    block = content[len(content) // 2 // 4096 * 4096:][:64]
    places = [found.start() for found in re.finditer(re.escape(block), raw)]
    assert places, "the file is not on the disk"
    for place in places:
        raw[place] ^= 1
    disk.write_bytes(raw)


def check(*argv):
    parser = argparse.ArgumentParser()
    for name in ("root", "kernel", "linux", "ramdisk", "work"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument("--from", dest="first", type=int, default=1, help="with the disk of an earlier run")
    parser.add_argument("--to", dest="last", type=int, default=7)
    args = parser.parse_args(argv)
    args.work.mkdir(parents=True, exist_ok=True)
    iso, installer = image(args)
    server = ThreadingHTTPServer((SERVER, 80), Releases)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    disk, new = args.work / "disk.raw", args.work / "installed.raw"
    for path, size in ((disk, 256 << 20), (new, 8 << 30)):
        if args.first == 1 or path is new:
            with path.open("wb") as blank:
                blank.truncate(size)
    for number, (part, on, network) in enumerate([
            (without_network, disk, False), (first, disk, True), (again, disk, True), (turned_off, disk, True),
            (stopped, disk, True), (install, new, False), (installed, new, True)], 1):
        if not args.first <= number <= args.last:
            continue
        Releases.asked.clear()
        if part is turned_off:
            damage(disk, Releases.files["test-linux"])
        window, start = (Window, installer) if part is install else (Desktop, iso)
        with window(start, on, network) as toren:
            def picture(name):
                if args.screenshots:
                    path = (args.screenshots / f"{name}.png").resolve()
                    toren.qmp("screendump", {"filename": str(path), "format": "png"})

            try:
                part(toren, picture)
            finally:
                (args.work / f"serial-{number}.log").write_bytes(toren.transcript)
    return 0


if __name__ == "__main__":
    sys.exit(in_own_network(check))

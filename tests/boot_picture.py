#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Look at the screen while Toren starts with the desktop (docs/ABI.md, "The boot picture").

    boot_picture.py ISO POOL [PICTURES]     the login on an encrypted disk
    boot_picture.py --no-desktop ISO        an ISO whose first entry lacks the desktop's program

ISO starts an entry with `gui-desktop` by itself. POOL is the encrypted pool of tfs-server's ignored test
`write_unlock_test_pool` (password `test`). In order:

1. The logo and the bar are on the screen before the question, and no text.
2. A wrong password gives a red line, in the picture and in the text.
3. Typed recovery words are taken out of the text that the picture hides.
4. Esc shows the text and, pressed again, the picture. A password that is begun in the one is finished in the other.
5. The right password opens the disk, and the desktop takes the screen.

Without the desktop's program the text comes by itself, and the shell takes commands.
"""
import json
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402

# user/unlock/src/scene.rs.
BACKGROUND, GOLD, ERROR = (bytes.fromhex(c) for c in ("10141c", "d99a45", "ff6b6b"))


class Frame:
    def __init__(self, path):
        magic, size, _, self.pixels = path.read_bytes().split(b"\n", 3)
        assert magic == b"P6"
        self.width, self.height = map(int, size.split())

    def count(self, colour, rows=None):
        """How many pixels have `colour`, in all rows or in `rows`."""
        rows = rows or range(self.height)
        line = self.width * 3
        part = self.pixels[rows.start * line:rows.stop * line]
        return sum(part[at:at + 3] == colour for at in range(0, len(part), 3))

    def edge(self):
        """Pixels in the left tenth that are not the background: the picture has none, and the text begins there."""
        line, tenth = self.width * 3, self.width // 10 * 3
        rows = (self.pixels[y * line:y * line + tenth] for y in range(self.height))
        return sum(row[at:at + 3] != BACKGROUND for row in rows for at in range(0, tenth, 3))

    def is_picture(self):
        return self.edge() == 0 and self.count(GOLD) > 100

    def is_text(self):
        return self.edge() > 100 and self.count(BACKGROUND) > self.width * self.height // 2


class Toren:
    def __init__(self, folder, iso, options=()):
        self.folder, self.log = folder, folder / "serial.log"
        path = folder / "qmp"
        self.qemu = subprocess.Popen([
            "qemu-system-x86_64", "-M", "q35", "-cpu", "max", "-smp", "2", "-m", "1G", "-cdrom", iso, "-boot", "order=d",
            "-display", "none", "-nic", "none", "-no-reboot", "-serial", f"file:{self.log}", "-qmp", f"unix:{path},server", *options])
        qmp = socket.socket(socket.AF_UNIX)
        for _ in range(100):
            try:
                qmp.connect(str(path))
                break
            except OSError:
                time.sleep(0.1)
        self.qmp = qmp.makefile("rw")
        self.qmp.readline()
        self.command("qmp_capabilities")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.qemu.kill()
        self.qemu.wait()

    def command(self, name, **arguments):
        self.qmp.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
        self.qmp.flush()
        while True:
            answer = json.loads(self.qmp.readline())
            if "error" in answer:
                raise SystemExit(f"FAIL QEMU: {answer}")
            if "return" in answer:
                return

    def type(self, *keys):
        for key in keys:
            self.command("send-key", keys=[{"type": "qcode", "data": key}])
            time.sleep(0.15)

    def text(self):
        return self.log.read_bytes() if self.log.exists() else b""

    def frame(self, name="screen"):
        path = self.folder / f"{name}.ppm"
        self.command("screendump", filename=str(path))
        return Frame(path)

    def wait(self, what, ready, seconds=60, name="screen", pause=0.2):
        deadline = time.monotonic() + seconds
        while not ready(self):
            if time.monotonic() > deadline or self.qemu.poll() is not None:
                raise SystemExit(f"FAIL {what}; the output ends with:\n{self.text()[-3000:].decode(errors='replace')}")
            time.sleep(pause)
        print(f"ok: {what}", flush=True)
        if name != "screen":
            (self.folder / f"{name}.ppm").write_bytes((self.folder / "screen.ppm").read_bytes())

    def screens_until(self, what, ready, seconds):
        """Every screen that differs from the one before it, until `ready`."""
        screens = []

        def keep(toren):
            is_ready = ready(toren)
            screen = toren.frame()
            if not screens or screen.pixels != screens[-1].pixels:
                screens.append(screen)
            return is_ready
        self.wait(what, keep, seconds, pause=0.03)
        return screens


def said(text, times=1):
    return lambda toren: toren.text().count(text) >= times


def login(folder, iso, pool):
    disk = folder / "disk.raw"
    gpt_disk.sealed(str(disk), pool)
    virtio = ["-device", "pcie-root-port,id=disk-port", "-drive", f"if=none,id=disk,format=raw,file={disk}",
              "-device", "virtio-blk-pci,bus=disk-port,drive=disk,disable-legacy=on,disable-modern=off"]
    with Toren(folder, iso, virtio) as toren:
        asked = b"\nPassword: "
        toren.wait("the picture comes before the question", lambda t: t.frame().is_picture(), 90, "loading")
        toren.wait("the disk's password is asked for", said(asked), 90)
        toren.wait("in the picture", lambda t: t.frame().is_picture(), name="login")
        toren.type("n", "o", "ret")
        toren.wait("a wrong password is refused", said(b"Wrong password"))
        toren.wait("with a red line", lambda t: t.frame().count(ERROR) > 20 and t.frame().is_picture(), name="wrong")
        cleared = b"\x1b[2J"
        before = toren.text().count(cleared)
        toren.type("tab", *"able", "tab")
        toren.wait("half-typed recovery words leave the hidden text with Tab", said(cleared, before + 1))
        toren.type("tab", *"able", "ret")
        toren.wait("too few words are refused", said(b"the recovery key has 24"))
        toren.wait("and leave it too, with the picture still there", lambda t: said(cleared, before + 2)(t) and t.frame().is_picture())
        toren.type("tab", "t", "e", "esc")
        toren.wait("Esc shows the text", lambda t: t.frame().is_text(), name="text")
        toren.type("s", "esc")
        toren.wait("and the picture again", lambda t: t.frame().is_picture())
        toren.type("t", "ret")
        toren.wait("the password opens the disk", said(b"Unlocked."))
        toren.wait("the desktop starts", said(b"gui-launcher: ready"))
        toren.wait("and has the screen", lambda t: t.frame().edge() > 100, name="desktop")


def no_desktop(folder, iso):
    with Toren(folder, iso) as toren:
        # Without a disk to unlock the picture stands for half a second, and looking at one takes as long. So they are looked at
        # afterwards.
        screens = toren.screens_until("the shell is there", said(b"toren:/>"), 90)
        if not any(screen.is_picture() for screen in screens):
            raise SystemExit(f"FAIL the picture never came, in {len(screens)} screens")
        print("ok: the picture came before it", flush=True)
        toren.wait("the text comes by itself", lambda t: t.frame().is_text())
        toren.type("v", "e", "r", "ret")
        toren.wait("and the shell takes commands", said(b"toren:/>", 2))


def main():
    with tempfile.TemporaryDirectory(prefix="boot-picture-") as folder:
        if sys.argv[1] == "--no-desktop":
            no_desktop(Path(folder), sys.argv[2])
            return
        try:
            login(Path(folder), sys.argv[1], sys.argv[2])
        finally:
            if len(sys.argv) > 3:
                for file in Path(folder).glob("*.ppm"):
                    (Path(sys.argv[3]) / file.name).write_bytes(file.read_bytes())


if __name__ == "__main__":
    main()

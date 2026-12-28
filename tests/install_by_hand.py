#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Install Toren from the ISO that people get, as they do: with a keyboard, and nothing changed.

    install_by_hand.py <directory for its files> <ISO> <its kernel> <QEMU and its options...>

The other install cases (tests/run.sh) run a kernel that types for itself. This one starts the ISO of
`make iso`, chooses "Install Toren OS" in its menu, installs an encrypted system (the recovery words
are read off the screen and typed back), and then starts the disk alone twice: it is unlocked with the
password, a file is written, two boot settings are changed, and after a power-off both apply and the file is still there. If the ISO has the apps that
come with Toren (`make iso LINUX_APPS=...`), they have to be there too. Every boot ends with the
shell's `shutdown`, so QEMU must end by itself. Exit status 0 if all is well.
"""
import re
import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402

KEYS = {" ": "spc", "/": "slash", ".": "dot", "-": "minus"}
PASSWORD = "test"
SLOT_A = 3
ENTRY = "Install Toren OS"
APPS = "/linux-apps.bundle"
PROMPT = rb"toren:/> "  # What the drivers log may come right after it.
START = time.monotonic()


def say(text):
    print(f"[{time.monotonic() - START:4.0f} s] {text}", flush=True)


class Machine:
    """One start of the machine. Without a display, so that the boot menu is on the serial port too."""

    def __init__(self, out, name, qemu, disk, iso=None):
        self.log, monitor = out / f"{name}.log", out / f"{name}.mon"
        self.name, self.read = name, 0
        say(f"boot: {name}")
        # OVMF keeps its boot order in this file; without it the disk is always found.
        subprocess.run(["mdel", "-i", f"{disk}@@1M", "::/NvVars"], capture_output=True)
        cd = [] if iso is None else [
            "-drive", f"if=none,id=cd,media=cdrom,readonly=on,file={iso}", "-device", "ide-cd,drive=cd,bootindex=0"]
        self.qemu = subprocess.Popen([
            *qemu, "-no-reboot", "-vga", "none", "-display", "none", "-net", "none",
            "-serial", f"file:{self.log}", "-monitor", f"unix:{monitor},server,nowait", *cd,
            "-drive", f"if=none,id=disk,format=raw,file={disk}", "-device", "pcie-root-port,id=disk-port",
            "-device", "virtio-blk-pci,bus=disk-port,drive=disk,disable-legacy=on,disable-modern=off",
        ])
        self.monitor = socket.socket(socket.AF_UNIX)
        self.monitor.settimeout(3)
        for _ in range(100):
            if monitor.exists():
                break
            time.sleep(0.1)
        self.monitor.connect(str(monitor))

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.qemu.kill()
        self.qemu.wait()
        self.monitor.close()

    def text(self):
        data = self.log.read_bytes() if self.log.exists() else b""
        return re.sub(rb"\x1b\[[0-9;?=]*[A-Za-z]", b"", data).replace(b"\r", b"")

    def wait(self, what, seconds=60):
        """The first match after what the last `wait` found."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            text = self.text()
            if found := re.compile(what).search(text, self.read):
                self.read = found.end()
                return found
            if self.qemu.poll() is not None:
                break
            time.sleep(0.05)
        raise SystemExit(f"FAIL {self.name}: no {what}; the output so far:\n"
                         f"{self.text()[self.read:].decode(errors='replace')[-6000:]}")

    def key(self, key):
        self.monitor.sendall(f"sendkey {key} 40\n".encode())
        time.sleep(0.12)

    def type(self, line):
        for key in line:
            self.key(KEYS.get(key, f"shift-{key.lower()}" if key.isupper() else key))
        self.key("ret")

    def choose(self, iso_entries):
        """Press down to the install entry in the boot menu, and Enter."""
        self.wait(re.escape(ENTRY).encode(), 60)
        for _ in range(iso_entries.index(ENTRY)):
            self.key("down")
        self.key("ret")

    def unlock(self):
        self.wait(rb"Password: $", 150)
        self.type(PASSWORD)
        self.wait(rb"Unlocked\.")
        self.wait(PROMPT)

    def shut_down(self):
        """`shutdown` must turn the machine off, and nothing of the tests may have been in it."""
        self.type("shutdown")
        try:
            code = self.qemu.wait(60)
        except subprocess.TimeoutExpired:
            raise SystemExit(f"FAIL {self.name}: `shutdown` did not turn the machine off")
        text = self.text()
        if code != 0 or b"TEST: " in text:
            raise SystemExit(f"FAIL {self.name}: QEMU ended with {code}, or the kernel ran a test:\n"
                             f"{text[-3000:].decode(errors='replace')}")
        say(f"{self.name}: turned off")


def menu(iso, out):
    """The ISO's own boot menu."""
    conf = out / "limine.conf"
    subprocess.run(["xorriso", "-osirrox", "on", "-indev", iso, "-extract", "/boot/limine/limine.conf", conf],
                   check=True, capture_output=True)
    return conf.read_text()


def install(pc, has_apps):
    pc.wait(PROMPT, 150)
    pc.type("install")
    code = pc.wait(rb"type this code[^\n]*\n\s*install ([A-Z2-9]{4})\n")[1].decode()
    pc.wait(PROMPT)
    pc.type(f"install {code}")
    pc.wait(rb"\(Enter: 1\): ")
    pc.type("")
    # The grid of 24 numbered words, up to what the installer says of them.
    pc.wait(rb"Your recovery key")
    grid = pc.wait(rb"(?s)(.*?)Write these 24 words")[1]
    words = {int(n): word.decode() for n, word in re.findall(rb"\b(\d+)\.? +([a-z]+)", grid)}
    if sorted(words) != list(range(1, 25)):
        raise SystemExit(f"FAIL no 24 recovery words:\n{grid.decode(errors='replace')}")
    say("the 24 recovery words are on the screen")
    pc.wait(rb"written them down")
    pc.type("")
    asked = 0
    while True:
        found = pc.wait(rb"Word (\d+): |Press Enter\.\n|New password: |Again: |Type weak|installer: done\.|FAIL|WARNING", 3600 if has_apps else 180)
        if found[1]:
            asked += 1
            pc.type(words[int(found[1])])
        elif found[0].startswith(b"Press"):
            pc.type("")
        elif found[0] in (b"New password: ", b"Again: "):
            pc.type(PASSWORD)
        elif found[0] == b"Type weak":
            pc.type("weak")
        else:
            break
    if found[0] != b"installer: done." or asked < 4:
        raise SystemExit(f"FAIL the installer asked for {asked} words and ended with {found[0]!r}")
    say("installed, encrypted")
    pc.wait(PROMPT)


def main():
    out, iso, kernel = (Path(a) for a in sys.argv[1:4])
    qemu = sys.argv[4:]
    disk = out / "disk.raw"
    config = menu(iso, out)
    has_apps = APPS in config
    with open(disk, "wb") as file:
        file.truncate((6 if has_apps else 2) << 30)

    names = [line[1:].strip() for line in config.splitlines() if line.startswith("/")]
    with Machine(out, "installer", qemu, disk, iso) as pc:
        pc.choose(names)
        install(pc, has_apps)
        pc.shut_down()
    slot = gpt_disk.partition(disk, SLOT_A)[0] * 512
    installed = subprocess.run(["mtype", "-i", f"{disk}@@{slot}", "::/boot/kernel"], check=True, capture_output=True).stdout
    if installed != kernel.read_bytes():
        raise SystemExit("FAIL the installed kernel is not the one of `make iso`")
    say("ok: the installed kernel is the one that ships")

    with Machine(out, "first", qemu, disk) as pc:
        pc.unlock()
        pc.type("write /a.txt written by hand")
        pc.wait(PROMPT)
        if has_apps:
            pc.type("ls /apps/linux")
            pc.wait(rb"org\.winehq\.Wine")
            pc.wait(PROMPT)
            say("ok: Wine is there")
        # What the kernel needs before the disk is unlocked goes into `toren/boot.conf`, for the next start.
        pc.type("settings get network.cards")
        pc.wait(rb"\nall\n")
        pc.type("settings set network.cards shielded")
        pc.wait(rb"boot setting cards is now shielded")
        pc.wait(PROMPT)
        pc.type("keymap se")
        pc.wait(rb"boot setting keymap is now se")
        pc.shut_down()
    with Machine(out, "second", qemu, disk) as pc:
        pc.wait(rb"Boot settings \(toren/boot\.conf\): lang=\w+ keymap=se time=- cards=shielded", 150)
        say("ok: the boot settings that were chosen in the running system apply")
        KEYS.update({"/": "shift-7", "-": "slash"})
        pc.unlock()
        pc.type("settings get network.cards")
        pc.wait(rb"\nshielded\n")
        pc.type("cat /a.txt")
        pc.wait(rb"\nwritten by hand\n")
        pc.wait(PROMPT)
        pc.shut_down()
    say("ok: the file is there after a power-off")
    return 0


if __name__ == "__main__":
    sys.exit(main())

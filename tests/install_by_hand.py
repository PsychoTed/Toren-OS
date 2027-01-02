#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Install Toren from the ISO that people get, as they do: with a keyboard, and nothing changed.

    install_by_hand.py [--usb | --stick] <directory for its files> <ISO> <its kernel> <QEMU and its options...>

The other install cases (tests/run.sh) run a kernel that types for itself. This one starts the ISO of
`make iso`, chooses "Install Toren OS (text)" in its menu, installs an encrypted system (the recovery words
are read off the screen and typed back), and then starts the disk alone twice: it is unlocked with the
password, a file is written, two boot settings are changed, and after a power-off both apply and the file is still there. On a
third start more protection holds at once, and to take it back needs the password behind Ctrl+Alt+Del (ADR-0028). If the ISO has the apps that
come with Toren (`make iso LINUX_APPS=...`), they have to be there too. Every boot ends with the
shell's `shutdown`, so QEMU must end by itself. Exit status 0 if all is well.

With `--usb` it is "Install Toren OS on a USB disk (text)" (docs/INSTALLER.md): the ISO is on a USB stick, the
disk and the keyboard are on the same USB controller, and there are three disks inside the computer, of
which not one byte may change. Two USB disks must be refused. The installed Toren must find its files on
the USB disk also when a disk inside has the same system and files, with the same identity.

With `--stick` it is "Set up Toren OS on this stick (text)": the same, but Toren is installed on the stick that has the
ISO, and it is another USB disk that may not change.
"""
import re
import shutil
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
ENTRY = "Install Toren OS (text)"
USB_ENTRY = "Install Toren OS on a USB disk (text)"
STICK_ENTRY = "Set up Toren OS on this stick (text)"
APPS = "/linux-apps.bundle"
PROMPT = rb"toren:/> "  # What the drivers log may come right after it.
START = time.monotonic()


def say(text):
    print(f"[{time.monotonic() - START:4.0f} s] {text}", flush=True)


def virtio(disk):
    return ["-drive", f"if=none,id=disk,format=raw,file={disk}", "-device", "pcie-root-port,id=disk-port",
            "-device", "virtio-blk-pci,bus=disk-port,drive=disk,disable-legacy=on,disable-modern=off"]


def cd(iso):
    return ["-drive", f"if=none,id=cd,media=cdrom,readonly=on,file={iso}", "-device", "ide-cd,drive=cd,bootindex=0"]


def usb(*disks):
    """A USB controller with a keyboard, a mouse, and the files `disks`. The computer starts from the first."""
    options = ["-device", "qemu-xhci,id=usb", "-device", "usb-kbd,bus=usb.0", "-device", "usb-mouse,bus=usb.0"]
    for number, disk in enumerate(disks):
        options += ["-drive", f"if=none,id=usb{number},format=raw,file={disk}",
                    "-device", f"usb-storage,bus=usb.0,id=stick{number},drive=usb{number}" + (",bootindex=0" if number == 0 else "")]
    return options


class Inside:
    """The disks inside the computer: virtio, SATA and NVMe. `check` ends the test if a byte of them changed."""

    def __init__(self, out):
        self.disks = [out / f"inside-{kind}.raw" for kind in ("virtio", "sata", "nvme")]
        for number, disk in enumerate(self.disks):
            with open(disk, "wb") as file:
                file.truncate(64 << 20)
                file.write(f"inside {number}".encode() * 512)
        self.sums = [self.sum(disk) for disk in self.disks]

    @staticmethod
    def sum(disk):
        return subprocess.run(["sha256sum", disk], check=True, capture_output=True).stdout.split()[0]

    def replace_first(self, disk):
        """Now the first is a copy of `disk`, but the firmware cannot read its FAT partitions: it would keep its
        settings on one."""
        subprocess.run(["cp", "--sparse=always", disk, self.disks[0]], check=True)
        with open(self.disks[0], "r+b") as file:
            for number in (1, SLOT_A):
                file.seek(gpt_disk.partition(disk, number)[0] * 512)
                file.write(bytes(512))
        self.sums[0] = self.sum(self.disks[0])

    def options(self):
        first, sata, nvme = self.disks
        return [*virtio(first), "-drive", f"if=none,id=sata,format=raw,file={sata}", "-device", "ide-hd,drive=sata",
                "-drive", f"if=none,id=nvme,format=raw,file={nvme}", "-device", "nvme,serial=inside,drive=nvme"]

    def check(self, pc):
        if re.search(rb"(virtio-blk|ahci|nvme|sdhci)(-driver)?[: ].*(driver started|serves|sectors)", pc.text()):
            raise SystemExit(f"FAIL {pc.name}: a driver for a disk inside the computer was started")
        for disk, was in zip(self.disks, self.sums):
            if self.sum(disk) != was:
                raise SystemExit(f"FAIL {pc.name}: {disk.name} changed")
        say(f"ok: {pc.name}: not one byte changed on the disks inside")


class Machine:
    """One start of the machine. Without a display, so that the boot menu is on the serial port too."""

    def __init__(self, out, name, qemu, devices, clean=None):
        self.log, monitor = out / f"{name}.log", out / f"{name}.mon"
        self.name, self.read = name, 0
        say(f"boot: {name}")
        # OVMF keeps its boot order in this file; without it the disk is always found.
        if clean:
            subprocess.run(["mdel", "-i", f"{clean}@@1M", "::/NvVars"], capture_output=True)
        self.qemu = subprocess.Popen([
            *qemu, "-no-reboot", "-vga", "none", "-display", "none", "-net", "none",
            "-serial", f"file:{self.log}", "-monitor", f"unix:{monitor},server,nowait", *devices,
        ])
        self.monitor = socket.socket(socket.AF_UNIX)
        self.monitor.settimeout(3)
        # QEMU makes the file a moment before it listens there, and an earlier run may have left one.
        for tries in range(100, 0, -1):
            try:
                self.monitor.connect(str(monitor))
                break
            except OSError:
                if tries == 1 or self.qemu.poll() is not None:
                    self.qemu.kill()
                    raise
                time.sleep(0.1)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.qemu.kill()
        self.qemu.wait()
        self.monitor.close()

    def text(self):
        data = self.log.read_bytes() if self.log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;?=]*[A-Za-z]|(\[[0-9;?=]*)?\Z)", b"", data).replace(b"\r", b"")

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

    def command(self, line):
        self.monitor.sendall(f"{line}\n".encode())

    def key(self, key):
        self.monitor.sendall(f"sendkey {key} 40\n".encode())
        time.sleep(0.12)

    def type(self, line):
        for key in line:
            self.key(KEYS.get(key, f"shift-{key.lower()}" if key.isupper() else key))
        self.key("ret")

    def stop_countdown(self, entry):
        """Wait for the boot menu with `entry` until it takes keys, with its first entry chosen."""
        entry = re.escape(entry).encode()
        self.wait(entry, 60)
        self.wait(rb"Booting automatically", 60)
        # The firmware can lose what is typed right after the menu is drawn. A key that arrived draws it again.
        for _ in range(8):
            self.key("home")
            time.sleep(0.4)
            if re.compile(entry).search(self.text(), self.read):
                return
        raise SystemExit(f"FAIL {self.name}: the boot menu takes no keys")

    def choose(self, iso_entries, entry):
        """Press down to `entry` in the boot menu, and Enter. First to its folder, and Enter to open that, if it is in one."""
        folder = next(name for name, inside in iso_entries.items() if entry in (name, *inside))
        self.stop_countdown(folder)
        for _ in range(list(iso_entries).index(folder)):
            self.key("down")
        self.key("ret")
        if entry == folder:
            return
        self.wait(re.escape(iso_entries[folder][0]).encode(), 10)
        for _ in range(iso_entries[folder].index(entry) + 1):
            self.key("down")
        # Only now: on a small screen the folder is longer than what is shown, and every key draws the menu again.
        self.wait(re.escape(entry).encode(), 10)
        self.key("ret")

    def unlock(self):
        # Not at the end of the output: the USB driver may write lines after it (DOS-352).
        self.wait(rb"\nPassword: ", 150)
        self.type(PASSWORD)
        self.wait(rb"Unlocked\.", 150)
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


def entries(config):
    """What the boot menu `config` shows: each name, and for a folder the names in it."""
    menu = {}
    for slashes, name in re.findall(r"^(//?)([^/].*)$", config, re.M):
        if slashes == "/":
            inside = menu[name] = []
        else:
            inside.append(name)
    return menu


def text_first(disk):
    """`disk`, an installed one or a system for it, starts "Toren OS (text)" by itself from now on, and not the desktop."""
    # Read and not mapped: to look at a hole through a mapping would fill it, where the disk lies in memory (/dev/shm).
    head, window, step = b"# Limine configuration\n", 65536, 16 << 20
    menus = 0
    with open(disk, "r+b") as file:
        at = 0
        while True:
            file.seek(at)
            data = file.read(step + window)
            start = data.find(head)
            while 0 <= start < step:
                names = re.findall(rb"^/(.*)$", data[start:start + window], re.M)
                new = b"default_entry: %d\n" % (names.index(b"Toren OS (text)") + 1)
                # In the place of a comment, so that the file is as long as it was and stays where it is.
                file.seek(at + start)
                file.write(new + b"#" * (len(head) - len(new) - 1) + b"\n")
                menus += 1
                start = data.find(head, start + 1)
            if len(data) <= step:
                break
            at += step
    if not menus:
        raise SystemExit(f"FAIL {disk}: no boot menu")


def install(pc, has_apps, size="", disk=None):
    """Install encrypted, with the first choice everywhere, and `size` GiB if it asks. `disk`: the number of one of several."""
    command = "install" if disk is None else f"install {disk}"
    pc.wait(PROMPT, 150)
    pc.type(command)
    code = pc.wait(rb"type this code[^\n]*\n\s*" + command.encode() + rb" ([A-Z2-9]{4})\n")[1].decode()
    pc.wait(PROMPT)
    pc.type(f"{command} {code}")
    # Where to put it, how much, encrypted or not: what is asked depends on the disk.
    while (found := pc.wait(rb"Enter: (1|all)\): |Your recovery key"))[1]:
        pc.type(size if found[1] == b"all" else "")
    # The grid of 24 numbered words, up to what the installer says of them.
    grid = pc.wait(rb"(?s)(.*?)Write these 24 words")[1]
    words = {int(n): word.decode() for n, word in re.findall(rb"\b(\d+)\.? +([a-z]+)", grid)}
    if sorted(words) != list(range(1, 25)):
        raise SystemExit(f"FAIL no 24 recovery words:\n{grid.decode(errors='replace')}")
    say("the 24 recovery words are on the screen")
    pc.wait(rb"written them down")
    pc.type("")
    asked = 0
    while True:
        found = pc.wait(rb"Word (\d+): |Press Enter\.\n|New password: |Again: |Type weak|Type the code (?=[A-Z2-9]{4} to begin)|installer: done\.|FAIL|WARNING", 3600 if has_apps else 180)
        if found[1]:
            asked += 1
            pc.type(words[int(found[1])])
        elif found[0].startswith(b"Press"):
            pc.type("")
        elif found[0] in (b"New password: ", b"Again: "):
            pc.type(PASSWORD)
        elif found[0] == b"Type weak":
            pc.type("weak")
        elif found[0] == b"Type the code ":
            pc.wait(rb"nothing is written\): ")
            pc.type(code)
        else:
            break
    if found[0] != b"installer: done." or asked < 4:
        raise SystemExit(f"FAIL the installer asked for {asked} words and ended with {found[0]!r}")
    say("installed, encrypted")
    pc.wait(PROMPT)


def pull_out(pc, out):
    """A stick that is put in while Toren runs is left alone, and the keyboard outlives the disk."""
    late = out / "late.raw"
    with open(late, "wb") as file:
        file.truncate(64 << 20)
    pc.command(f"drive_add 0 if=none,id=late,format=raw,file={late}")
    pc.command("device_add usb-storage,bus=usb.0,drive=late")
    pc.wait(rb"USB mass storage came after the disk was chosen: not used")
    pc.type("log save")
    pc.wait(rb"Not saved: Toren runs from a USB disk")
    pc.wait(PROMPT)
    pc.command("device_del stick0")
    pc.type("write /b.txt too late")
    pc.wait(rb"usb-disk: FAIL .*refusing further requests")
    pc.wait(PROMPT)
    pc.type("ver")
    pc.wait(rb"Toren OS")
    pc.wait(PROMPT)
    if late.stat().st_blocks:
        raise SystemExit(f"FAIL {late.name} was written to")
    say("ok: a new stick is not touched, and the keyboard works without the disk")


def allow_less(pc):
    """More protection holds at once. Less is saved only once the user has allowed it, with the password, behind Ctrl+Alt+Del."""
    pc.type("security")
    # One core.
    pc.wait(rb"virtual machines only, this computer has too few cores for web pages")
    pc.wait(PROMPT)
    pc.type("settings set security.threads one")
    pc.wait(rb"boot setting threads is now one")
    pc.wait(PROMPT)
    pc.type("security")
    pc.wait(rb"one works, the other rests")
    pc.wait(PROMPT)
    # QEMU's processor has nothing against Spectre v2, so the kernel does not take this one, and it is only saved.
    pc.type("settings set security.branches all")
    pc.wait(rb"boot setting branches is now all")
    pc.wait(PROMPT)
    say("ok: more protection holds without a restart")
    saved = rb"boot setting threads is now guard"
    pc.type("settings set security.threads guard")
    pc.wait(rb"Not saved yet: this is less protection")
    pc.wait(PROMPT)
    pc.type("security")
    pc.wait(rb"one works, the other rests")
    pc.wait(PROMPT)
    pc.type("session --desktop gui-control-server")
    pc.wait(rb"gui-launcher: ready", 90)
    pc.key("ctrl-alt-delete")
    time.sleep(3)  # Until it is known what is asked, a letter could be a shortcut key.
    if saved in pc.text():
        raise SystemExit("FAIL less protection was saved before anybody allowed it")
    before = len(pc.text())
    pc.type(PASSWORD)
    pc.wait(rb"settings-server: the user allowed less protection", 90)
    pc.wait(saved)
    time.sleep(2)
    if rb"does not hold now" in pc.text()[before:]:
        raise SystemExit("FAIL the kernel did not take the choice")
    say("ok: less protection is saved after the password behind Ctrl+Alt+Del, and not before")


def main():
    on_stick = sys.argv[1] == "--stick"
    on_usb = on_stick or sys.argv[1] == "--usb"
    arguments = sys.argv[1 + on_usb:]
    out, iso, kernel = (Path(a) for a in arguments[:3])
    qemu = arguments[3:]
    disk = out / "disk.raw"
    config = menu(iso, out)
    has_apps = APPS in config
    with open(disk, "wb") as file:
        file.truncate((6 if has_apps else 2) << 30)

    names = entries(config)
    if on_stick:
        # The disk starts with the ISO, as a stick that it was written to.
        with open(iso, "rb") as source, open(disk, "r+b") as file:
            shutil.copyfileobj(source, file, 1 << 20)
        inside = Inside(out)
        other = out / "other.raw"
        with open(other, "wb") as file:
            file.truncate(2 << 30)
        installer = usb(disk, other) + inside.options()
    elif on_usb:
        # A stick can be written to, and the firmware does: not the ISO itself.
        stick = out / "stick.raw"
        subprocess.run(["cp", iso, stick], check=True)
        inside = Inside(out)
        other = out / "other.raw"
        with open(other, "wb") as file:
            file.truncate(2 << 30)
        with Machine(out, "two-disks", qemu, usb(stick, disk, other) + inside.options()) as pc:
            pc.choose(names, USB_ENTRY)
            pc.wait(rb"2 USB disks could be the one that is meant, so none is used", 150)
            pc.wait(PROMPT)
            pc.type("install")
            pc.wait(rb"installer: no USB disk, or more than one: nothing was written")
            pc.wait(PROMPT)
            pc.shut_down()
            inside.check(pc)
        for untouched in (disk, other):
            if untouched.stat().st_blocks:
                raise SystemExit(f"FAIL {untouched.name} was written to")
        say("ok: two USB disks are one too many, and neither was written to")
        installer = usb(stick, disk) + inside.options()
    else:
        installer = virtio(disk) + cd(iso)
    roomy = qemu
    if on_stick:
        # Installed on a computer that could spend 512 MiB on the password, and then moved to one that cannot (DOS-333).
        memory = qemu.index("-m") + 1
        roomy, qemu = ([*qemu[:memory], size, *qemu[memory + 1:]] for size in ("1536M", "896M"))
    with Machine(out, "installer", roomy, installer) as pc:
        pc.choose(names, STICK_ENTRY if on_stick else USB_ENTRY if on_usb else ENTRY)
        install(pc, has_apps)
        pc.shut_down()
        if on_usb:
            inside.check(pc)
        if on_stick and other.stat().st_blocks:
            raise SystemExit(f"FAIL {other.name} was written to")
    slot = gpt_disk.partition(disk, SLOT_A)[0] * 512
    installed = subprocess.run(["mtype", "-i", f"{disk}@@{slot}", "::/boot/kernel"], check=True, capture_output=True).stdout
    if installed != kernel.read_bytes():
        raise SystemExit("FAIL the installed kernel is not the one of `make iso`")
    say("ok: the installed kernel is the one that ships")

    def alone():
        return usb(disk, other) + inside.options() if on_usb else virtio(disk)

    if on_usb:
        inside.replace_first(disk)
    with Machine(out, "first", qemu, alone(), disk) as pc:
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
        if on_usb:
            inside.check(pc)
    with Machine(out, "second", qemu, alone(), disk) as pc:
        where = b"usb" if on_usb else b"-"
        pc.wait(rb"Boot settings \(toren/boot\.conf\): lang=\w+ keymap=se time=- cards=shielded disk=" + where, 150)
        say("ok: the boot settings that were chosen in the running system apply")
        KEYS.update({"/": "shift-7", "-": "slash"})
        pc.unlock()
        pc.type("settings get network.cards")
        pc.wait(rb"\nshielded\n")
        pc.type("cat /a.txt")
        pc.wait(rb"\nwritten by hand\n")
        pc.wait(PROMPT)
        if on_usb:
            pull_out(pc, out)
        pc.shut_down()
        if on_usb:
            inside.check(pc)
    say("ok: the file is there after a power-off")
    # Two threads in each core, so that there is something to choose. The last -smp counts.
    text_first(disk)
    with Machine(out, "allow", qemu, [*alone(), "-vga", "std", "-smp", "4,cores=2,threads=2"], disk) as pc:
        pc.unlock()
        allow_less(pc)
    return 0


if __name__ == "__main__":
    sys.exit(main())

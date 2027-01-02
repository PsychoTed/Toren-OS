#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Install Toren with the window that does so, beside another system, and start what it made (docs/INSTALLER.md, "The window").

The boot entry "Install Toren OS" of the ISO is started as it is; only which entry is the first choice is changed, in a copy of
the ISO. The disk is laid out as Windows leaves it when its partition was made smaller (`tests/gpt_disk.py windows-room`).

1. The window is there by itself, says that a network cable is connected, and shows the disk with what is on it. Swedish
   is chosen, and changes its texts.
2. Toren gets 3 of the 5 free GiB, and the rest becomes a partition that Windows can use too. The disk is encrypted: the 24
   words are read in the window and four of them typed back.
   Before that a blank disk gets a partition with "Only change the disk", which installs nothing.
3. Until the button with the code is pressed not one byte of the disk has changed. Afterwards every byte outside the new
   partitions and the table is as it was.
   The ISO has a large bundle of apps, as the ones that people get. The window opens all the same, and says at the end that
   its app is missing.
4. The button on the last page restarts the computer, with the ISO already taken out.
5. The disk starts alone and is unlocked with the password. It has the language, keyboard and time zone that were chosen, and the shared partition
   is an exFAT that Linux' own `fsck.exfat` finds nothing wrong with, if it is there.
6. Its desktop asks the server for the web browser that was chosen, by itself. The server is this script, as for
   check-library.py: the ISO has `packages/test-service`.
7. "Set up Toren OS on this stick" installs on the stick that the computer was started from. That such a stick starts is
   tested with the installer that has commands (`install-by-hand-stick`).

Usage: check-install-toren.py ISO [PICTURES]
"""
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
import gpt_disk  # noqa: E402
import install_beside as beside  # noqa: E402
from install_by_hand import PROMPT, Inside, usb, virtio  # noqa: E402
from own_network import SERVER, in_own_network  # noqa: E402
from toren_qemu import Toren  # noqa: E402

APP = "install-toren"
ADAPTER = ["-device", "qemu-xhci,id=xhci", "-netdev", "user,id=net0", "-device", "usb-net,netdev=net0,bus=xhci.0"]
ENTRY = "Install Toren OS"
STICK_ENTRY = "Set up Toren OS on this stick"
# How the list of disks begins with the one of `blank`.
BLANK = "QEMU NVMe"
# A stick with the ISO starts with UEFI only.
OVMF = os.environ.get("OVMF", "/usr/share/ovmf/OVMF.fd")
SIZE = 3
# Bytes in the bundle of apps (the one with Wine has 600 MB), and the computer's memory. Copying it took longer than the
# desktop waited for the window, from four times the bundle's size in free memory on.
BUNDLE = 300 << 20
MEMORY = "2G"
# QEMU presses the keys of a US keyboard, and the installed Toren has the Swedish one, where "-" is on the key of "/".
DESKTOP = "session --desktop gui-control-server".replace("-", "/")
NO_APPS = "org.toren.NotThere could not be installed from here"
# The free places of the table, in the order in which they are used.
SHARED, ESP, TOREN, SLOT_A, SLOT_B, SWAP = 4, 6, 7, 8, 9, 10
# What swapping gets of Toren's part, in MiB (ADR-0039).
SWAP_SIZE = SIZE * 1024 // 8


def first_choice(iso, entry, to):
    """A copy of the ISO that starts `entry` at once: its own menu, with that as the first choice."""
    data = iso.read_bytes()
    start = data.index(b"# Limine configuration\n")
    head = data.index(b"\ntimeout: 5\n", start)
    if b"\n//%b\n" % entry.encode() not in data[head:head + 65536]:
        raise SystemExit(f"FAIL {iso}: no {entry} in the menu")
    # In the place of comments, so that the file is as long as it was.
    new = b"timeout: 0\ndefault_entry: Install or update/%b\n" % entry.encode()
    data = bytearray(data)
    data[start:head + 12] = new + b"#" * (head + 11 - start - len(new)) + b"\n"
    to.write_bytes(data)


def with_apps(iso, to):
    """A copy of the ISO with a large bundle of apps, as the real one with Wine, which CI does not have. Its only app has no
    files, so the installer must say that it is missing: then it has read the bundle."""
    module = b"    module_path: boot():/boot/user/installer\n"
    root = to.parent / "root"
    subprocess.run(["xorriso", "-osirrox", "on", "-indev", iso, "-extract", "/", root], check=True, capture_output=True)
    subprocess.run(["chmod", "-R", "u+w", root], check=True)
    config = root / "boot/limine/limine.conf"
    lines = config.read_bytes()
    apps = module.replace(b"installer", b"linux-apps.bundle")
    config.write_bytes(lines.replace(apps, b"").replace(module, module + apps))
    app = b"org.toren.NotThere"
    with open(root / "boot/user/linux-apps.bundle", "wb") as file:
        file.write(b"TOREN-APPS-1\0\0\0\0" + struct.pack("<QI", int(time.time()), len(app)) + app + struct.pack("<I", 0))
        file.truncate(BUNDLE)
    subprocess.run(["make", "-C", ROOT, "pack-iso", f"ISO_ROOT={root}", f"ISO={to}"], check=True, stdout=subprocess.DEVNULL)
    shutil.rmtree(root)


class Window(Toren):
    pictures = None
    # What `Inside.check` asks for.
    name = "the window"

    def text(self):
        return bytes(self.transcript)

    def press(self, name, role="Button"):
        """Click what begins so."""
        def there(nodes):
            return any(n.role == role and n.name.startswith(name) and "disabled" not in n.flags for n in nodes)
        nodes = self.wait(there, 60)
        self.click(next(n for n in nodes if n.role == role and n.name.startswith(name)))

    def says(self, text, timeout=60):
        return self.wait(lambda nodes: any(text in n.name for n in nodes), timeout)

    def write(self, text):
        for letter in text:
            self.key({" ": "spc"}.get(letter, letter))

    def keep(self, name):
        if self.pictures is None:
            return
        time.sleep(1)
        width, pixels = self.picture()
        height = len(pixels) // 3 // width
        (self.pictures / f"{name}.ppm").write_bytes(b"P6 %d %d 255\n" % (width, height) + pixels)


def cable(pc):
    """Through the driver VM, as an adapter on a real computer."""
    pc.says("En nätverkskabel är ansluten.", 120)


def type_code(pc):
    nodes = pc.says("Skriv den här koden")
    code = next(m[1] for n in nodes if (m := re.search(r"Skriv den här koden för att börja: ([A-Z2-9]{4})$", n.name)))
    pc.write(code.lower())
    pc.says("Kod: " + code.lower())
    return nodes


def change_only(pc, disk):
    """A blank disk gets one partition, and Toren is not installed."""
    pc.press(BLANK, "ListItem")
    pc.press("Ändra bara disken")
    pc.press("Nästa")
    pc.press("Töm hela disken")
    pc.press("Ledigt", "ListItem")
    pc.press("Ny partition")
    pc.write("1")
    pc.press("Namn: ")
    pc.write("games")
    pc.press("OK")
    pc.keep("5-only-disk")
    pc.press("Nästa")
    type_code(pc)
    if any(disk.read_bytes()):
        raise SystemExit("FAIL the blank disk changed before the button was pressed")
    pc.press("Ändra disken")
    pc.says("Disken är ändrad", 120)
    pc.keep("11-only-disk")
    pc.press("Till diskarna")
    pc.says("QEMU NVMe Ctrl, Partitioner: 1 (games)")
    print("ok: a disk was changed without installing", flush=True)


def restart(pc):
    """The button on the last page. QEMU ends instead of starting again."""
    pc.press("Starta om")
    if pc.qemu.wait(60) != 0:
        raise SystemExit("FAIL the computer did not restart")


def secrets(pc):
    """The password, and four of the 24 words typed back."""
    pc.says("Lösenord: ")
    pc.write("test")
    pc.key("ret")
    pc.write("test")
    pc.press("Använd det fast det är kort", "CheckBox")
    pc.keep("7-password")
    pc.press("Nästa")
    nodes = pc.says("24. ")
    words = dict(m.groups() for n in nodes if (m := re.fullmatch(r"(\d+)\. ([a-z]+)", n.name)))
    if len(words) != 24:
        raise SystemExit(f"FAIL not 24 words: {nodes}")
    pc.press("Nästa")
    nodes = pc.says("Skriv de här fyra orden")
    asked = [m[1] for n in nodes if (m := re.match(r"Ord (\d+): ", n.name))]
    if len(asked) != 4:
        raise SystemExit(f"FAIL not four words are asked for: {nodes}")
    for number in asked:
        pc.write(words[number])
        pc.key("ret")


def install(iso, disk, before, pictures, network=cable, devices=ADAPTER, apps=True, blank=None):
    """`network` does what there is to do on the page about it. `apps`: the ISO has the large
    bundle. Returns everything that the computer wrote."""
    second = [] if blank is None else [
        "-drive", f"if=none,id=blank,format=raw,file={blank}", "-device", "nvme,serial=blank,drive=blank"]
    with Window(str(iso), memory=MEMORY, devices=virtio(disk) + second + devices + ["-boot", "d"]) as pc:
        pc.pictures, pc.app = pictures, APP
        pc.placed(pc.says("Language and place", 120))
        pc.home()
        pc.press("Svenska")
        pc.says("Språk och plats")
        pc.press("Svenskt")
        pc.wait(lambda nodes: any(n.name == "Svenskt" and "selected" in n.flags for n in nodes))
        pc.write("stockholm")
        pc.says("Tidszon: Stockholm")
        pc.keep("1-place")
        pc.press("Nästa")
        pc.says("Toren går att installera utan nätverk.")
        network(pc)
        pc.keep("2-network")
        pc.press("Nästa")
        nodes = pc.says("Vad Toren kan göra med den här datorn i dag.")
        expected = [("Grafik", "Visar bilden, ingen 3D än"), ("Diskar, Virtio", "Fungerar")]
        if any("xhci" in option for option in devices):
            expected.append(("USB", "Fungerar"))
        for start, end in expected:
            if not any(n.role == "ListItem" and n.name.startswith(start) and n.name.endswith(end) for n in nodes):
                raise SystemExit(f"FAIL the devices do not say {start} … {end}: {nodes}")
        pc.keep("3-devices")
        pc.press("Nästa")
        nodes = pc.says("Bredvid det som finns")
        if not any(n.role == "ListItem" and "Windows" in n.name for n in nodes):
            raise SystemExit(f"FAIL the disk is not shown with Windows: {nodes}")
        pc.keep("4-disk")
        if blank is not None:
            change_only(pc, blank)
            pc.press("virtio-blk", "ListItem")
            pc.press("Bredvid det som finns")
        pc.press("Nästa")
        pc.says("GiB till Toren")
        pc.write(str(SIZE))
        pc.press("Gör resten till en partition", "CheckBox")
        pc.says("SHARED")
        pc.keep("5-size")
        pc.press("Nästa")
        pc.says("Proton")
        pc.press("Webbläsare", "CheckBox")
        pc.keep("6-programs")
        pc.press("Nästa")
        secrets(pc)
        nodes = type_code(pc)
        erased = [n.name for n in nodes if "Raderas" in n.name]
        if erased:
            raise SystemExit(f"FAIL it says that something is erased: {erased}")
        pc.keep("9-check")
        if not beside.same(disk, before):
            raise SystemExit("FAIL the disk changed before the button was pressed")
        print("ok: nothing is written before the last button", flush=True)
        pc.press("Installera")
        pc.says("Stäng inte av datorn")
        pc.keep("10-works")
        started = time.monotonic()
        nodes = pc.wait(lambda nodes: any(n.name in ("Toren är installerat", "Installationen blev inte klar")
                                          for n in nodes), 900)
        if not any(n.name == "Toren är installerat" for n in nodes):
            raise SystemExit(f"FAIL {nodes}")
        if apps and not any(NO_APPS in n.name for n in nodes):
            raise SystemExit(f"FAIL it does not say that an app is missing: {nodes}")
        pc.keep("11-done")
        print(f"ok: installed in {time.monotonic() - started:.0f} s", flush=True)
        pc.qmp("eject", {"device": "ide2-cd0", "force": True})
        restart(pc)
        print("ok: it restarts though the stick is out", flush=True)
        return bytes(pc.transcript)


def install_on_stick(iso, out, pictures):
    """The entry "Set up Toren OS on this stick": the computer starts from a USB stick with the ISO, and Toren takes its place.
    Another USB disk and three disks inside are not touched."""
    stick, other, inside = out / "stick.raw", out / "other.raw", Inside(out)
    first_choice(iso, STICK_ENTRY, stick)
    for disk, size in ((stick, 8 << 30), (other, 2 << 30)):
        with open(disk, "ab") as file:
            file.truncate(size)
    with Window(None, devices=usb(stick, other) + inside.options() + ["-bios", OVMF]) as pc:
        pc.pictures, pc.app = pictures, APP
        pc.placed(pc.says("Language and place", 120))
        pc.home()
        pc.press("Svenska")
        pc.says("Språk och plats")
        pc.press("Nästa")
        pc.says("Toren går att installera utan nätverk.")
        pc.press("Nästa")
        pc.says("Vad Toren kan göra med den här datorn i dag.")
        pc.press("Nästa")
        nodes = pc.says("Stickan blir Toren")
        disks = [n.name for n in nodes if n.role == "ListItem"]
        if len(disks) != 1 or not disks[0].startswith("QEMU QEMU HARDDISK"):
            raise SystemExit(f"FAIL not only the stick is there: {disks}")
        pc.press("Hela disken")
        pc.keep("4-stick")
        pc.press("Nästa")
        pc.says("GiB till Toren")
        pc.press("Nästa")
        pc.says("Proton")
        pc.press("Nästa")
        secrets(pc)
        type_code(pc)
        pc.press("Installera")
        pc.says("Toren körs från den här stickan nu.", 600)
        pc.keep("11-stick")
        restart(pc)
        inside.check(pc)
    if other.stat().st_blocks:
        raise SystemExit("FAIL the other USB disk was written to")
    text = subprocess.run(["sgdisk", "-v", stick], capture_output=True, text=True).stdout
    if "No problems found" not in text:
        raise SystemExit(f"FAIL sgdisk: {text}")
    sizes = [(end + 1 - start) // 2048 for start, end, _ in (gpt_disk.partition(stick, n) for n in (1, 2, 3, 4))]
    if sizes[0] != 64 or sizes[1] < 7 << 10 or sizes[2:] != [256, 256]:
        raise SystemExit(f"FAIL the stick has partitions of {sizes} MiB")
    print("ok: Toren is on the stick that the computer was started from, and no other disk was touched", flush=True)


def check_disk(disk, before):
    text = subprocess.run(["sgdisk", "-v", disk], capture_output=True, text=True).stdout
    if "No problems found" not in text:
        raise SystemExit(f"FAIL sgdisk: {text}")
    mib = 1 << 20
    first = beside.GIB
    for number, size in ((ESP, 64), (SLOT_A, 256), (SLOT_B, 256), (TOREN, SIZE * 1024 - 576 - SWAP_SIZE), (SWAP, SWAP_SIZE), (SHARED, None)):
        start, end, _ = gpt_disk.partition(disk, number)
        if start * 512 != first or size not in (None, (end + 1 - start) * 512 // mib):
            raise SystemExit(f"FAIL partition {number} is at {start}..{end}, not {size} MiB from {first}")
        first = (end + 1) * 512
    size = disk.stat().st_size
    table = 34 * 512
    if not beside.same(before, disk, [(0, table), (beside.GIB, first), (size - table, size)]):
        raise SystemExit("FAIL something else on the disk changed")
    start, end, _ = gpt_disk.partition(disk, SHARED)
    part = disk.parent / "shared.raw"
    subprocess.run(["dd", f"if={disk}", f"of={part}", "bs=1M", f"skip={start // 2048}", f"count={(end + 1 - start) // 2048}",
                    "conv=sparse", "status=none"], check=True)
    if part.read_bytes()[3:11] != b"EXFAT   ":
        raise SystemExit("FAIL the shared partition is no exFAT")
    if shutil.which("fsck.exfat"):
        subprocess.run(["fsck.exfat", "-n", part], check=True, stdout=subprocess.DEVNULL)
    part.unlink()
    print("ok: only the new partitions and the table changed", flush=True)


class Flathub(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    asked = []

    def do_GET(self):
        self.asked.append(self.path)
        super().do_GET()

    def log_message(self, *_):
        pass


def tail(pc):
    """The last that it wrote, without what the desktop measures each second."""
    lines = pc.text().decode(errors="replace").splitlines()
    return "\n".join(line for line in lines if line and not line.startswith("gui-usage: "))[-4000:]


def is_asked_for(pc):
    """The desktop asks for the list of apps, which nobody has opened a window for."""
    deadline = time.monotonic() + 120
    while not any("/summaries/" in path for path in Flathub.asked):
        if time.monotonic() > deadline:
            raise SystemExit(f"FAIL the web browser is not asked for: {Flathub.asked}\n{tail(pc)}")
        time.sleep(0.5)
    print("ok: the program that was chosen is asked for", flush=True)


def check(iso, pictures=None):
    iso, pictures = Path(iso).resolve(), pictures and Path(pictures)
    server = ThreadingHTTPServer((SERVER, 80), partial(Flathub, directory=ROOT / "user/toren-flatpak/tests"))
    Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix="install-toren-") as folder:
        out = Path(folder)
        disk, before, copy = out / "disk.raw", out / "before.raw", out / "install.iso"
        subprocess.run([sys.executable, ROOT / "tests/gpt_disk.py", "windows-room", disk], check=True)
        beside.copy(disk, before)
        with_apps(iso, out / "apps.iso")
        first_choice(out / "apps.iso", ENTRY, copy)
        (out / "apps.iso").unlink()
        blank = out / "blank.raw"
        with open(blank, "wb") as file:
            file.truncate(2 << 30)
        install(copy, disk, before, pictures, blank=blank)
        start, end, _ = gpt_disk.partition(blank, 1)
        with open(blank, "rb") as file:
            file.seek(start * 512 + 3)
            if file.read(8) != b"EXFAT   " or (end + 1 - start) * 512 != 1 << 30:
                raise SystemExit("FAIL the partition that was made without installing is not as planned")
        check_disk(disk, before)
        # As much memory as it was installed with: checking the password takes a part of that.
        qemu = ["qemu-system-x86_64", "-M", "q35", "-cpu", "max", "-m", MEMORY, "-smp", "2"]
        beside.hand.text_first(disk)
        with beside.Machine(out, "disk", qemu, virtio(disk) + ADAPTER + ["-device", "VGA"]) as pc:
            pc.unlock()
            for key, value in (("locale.language", b"sv"), ("input.keymap", b"se"), ("locale.timezone", b"Europe/Stockholm"), ("updates.check", b"true")):
                pc.type(f"settings get {key}")
                pc.wait(rb"\n" + value + rb"\n")
                pc.wait(PROMPT)
            print("ok: the disk starts alone, and has the language, the keyboard, the time zone and the look for updates", flush=True)
            pc.type(DESKTOP)
            is_asked_for(pc)
        for used in (disk, before, blank):
            used.unlink()
        install_on_stick(iso, out, pictures)


if __name__ == "__main__":
    sys.exit(in_own_network(check))

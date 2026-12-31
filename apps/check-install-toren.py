#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Install Toren with the window that does so, beside another system, and start what it made (docs/INSTALLER.md, "The window").

The boot entry "Install Toren OS" of the ISO is started as it is; only which entry is the first choice is changed, in a copy of
the ISO. The disk is laid out as Windows leaves it when its partition was made smaller (`tests/gpt_disk.py windows-room`).

1. The window is there by itself, and shows the disk with what is on it. Swedish is chosen, and changes its texts.
2. Toren gets 3 of the 5 free GiB, and the rest becomes a partition that Windows can use too. The disk is encrypted: the 24
   words are read in the window and four of them typed back.
3. Until the button with the code is pressed not one byte of the disk has changed. Afterwards every byte outside the new
   partitions and the table is as it was.
   The ISO has a large bundle of apps, as the ones that people get. The window opens all the same, and says at the end that
   its app is missing.
4. The button on the last page restarts the computer, with the ISO already taken out.
5. The disk starts alone and is unlocked with the password. It has the language, keyboard and time zone that were chosen, and the shared partition
   is an exFAT that Linux' own `fsck.exfat` finds nothing wrong with, if it is there.

Usage: check-install-toren.py ISO [PICTURES]
"""
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
import gpt_disk  # noqa: E402
import install_beside as beside  # noqa: E402
from install_by_hand import PROMPT, virtio  # noqa: E402
from toren_qemu import Toren  # noqa: E402

APP = "install-toren"
ENTRY = "Install Toren OS"
SIZE = 3
# Bytes in the bundle of apps (the one with Wine has 600 MB), and the computer's memory. Copying it took longer than the
# desktop waited for the window, from four times the bundle's size in free memory on.
BUNDLE = 300 << 20
MEMORY = "2G"
NO_APPS = "not all apps that come with Toren are installed"
# The free places of the table, in the order in which they are used.
SHARED, ESP, TOREN, SLOT_A, SLOT_B = 4, 6, 7, 8, 9


def first_choice(iso, entry, to):
    """A copy of the ISO that starts `entry` at once: its own menu, with that as the first choice."""
    data = iso.read_bytes()
    start = data.index(b"# Limine configuration\n")
    head = data.index(b"\ntimeout: 5\n", start)
    number = re.findall(rb"^/(.*)$", data[head:head + 65536], re.M).index(entry.encode()) + 1
    # In the place of comments, so that the file is as long as it was.
    new = b"timeout: 0\ndefault_entry: %d\n" % number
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


def install(iso, disk, before, pictures):
    with Window(str(iso), memory=MEMORY, devices=virtio(disk) + ["-boot", "d"]) as pc:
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
        nodes = pc.says("Bredvid det som finns")
        if not any(n.role == "ListItem" and "Windows" in n.name for n in nodes):
            raise SystemExit(f"FAIL the disk is not shown with Windows: {nodes}")
        pc.keep("2-disk")
        pc.press("Nästa")
        pc.says("GiB till Toren")
        pc.write(str(SIZE))
        pc.press("Gör resten till en partition", "CheckBox")
        pc.says("SHARED")
        pc.keep("3-size")
        pc.press("Nästa")
        pc.says("Lösenord: ")
        pc.write("test")
        pc.key("ret")
        pc.write("test")
        pc.press("Använd det fast det är kort", "CheckBox")
        pc.keep("4-password")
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
        nodes = pc.says("Skriv den här koden")
        code = next(m[1] for n in nodes if (m := re.search(r"Skriv den här koden för att börja: ([A-Z2-9]{4})$", n.name)))
        erased = [n.name for n in nodes if "Raderas" in n.name]
        if erased:
            raise SystemExit(f"FAIL it says that something is erased: {erased}")
        pc.write(code.lower())
        pc.says("Kod: " + code.lower())
        pc.keep("6-check")
        if not beside.same(disk, before):
            raise SystemExit("FAIL the disk changed before the button was pressed")
        print("ok: nothing is written before the last button", flush=True)
        pc.press("Installera")
        pc.says("Stäng inte av datorn")
        pc.keep("7-works")
        started = time.monotonic()
        nodes = pc.wait(lambda nodes: any(n.name in ("Toren är installerat", "Installationen blev inte klar")
                                          for n in nodes), 900)
        if not any(n.name == "Toren är installerat" for n in nodes):
            raise SystemExit(f"FAIL {nodes}")
        if not any(NO_APPS in n.name for n in nodes):
            raise SystemExit(f"FAIL it does not say that an app is missing: {nodes}")
        pc.keep("8-done")
        print(f"ok: installed in {time.monotonic() - started:.0f} s", flush=True)
        pc.qmp("eject", {"device": "ide2-cd0", "force": True})
        pc.press("Starta om")
        if pc.qemu.wait(60) != 0:
            raise SystemExit("FAIL the computer did not restart")
        print("ok: it restarts though the stick is out", flush=True)


def check_disk(disk, before):
    text = subprocess.run(["sgdisk", "-v", disk], capture_output=True, text=True).stdout
    if "No problems found" not in text:
        raise SystemExit(f"FAIL sgdisk: {text}")
    mib = 1 << 20
    first = beside.GIB
    for number, size in ((ESP, 64), (SLOT_A, 256), (SLOT_B, 256), (TOREN, SIZE * 1024 - 576), (SHARED, None)):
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


def main():
    iso, pictures = Path(sys.argv[1]).resolve(), Path(sys.argv[2]) if len(sys.argv) > 2 else None
    with tempfile.TemporaryDirectory(prefix="install-toren-") as folder:
        out = Path(folder)
        disk, before, copy = out / "disk.raw", out / "before.raw", out / "install.iso"
        subprocess.run([sys.executable, ROOT / "tests/gpt_disk.py", "windows-room", disk], check=True)
        beside.copy(disk, before)
        with_apps(iso, out / "apps.iso")
        first_choice(out / "apps.iso", ENTRY, copy)
        (out / "apps.iso").unlink()
        install(copy, disk, before, pictures)
        check_disk(disk, before)
        # As much memory as it was installed with: checking the password takes a part of that.
        qemu = ["qemu-system-x86_64", "-M", "q35", "-cpu", "max", "-m", MEMORY, "-smp", "2"]
        with beside.Machine(out, "disk", qemu, virtio(disk)) as pc:
            pc.unlock()
            for key, value in (("locale.language", b"sv"), ("input.keymap", b"se"), ("locale.timezone", b"Europe/Stockholm")):
                pc.type(f"settings get {key}")
                pc.wait(rb"\n" + value + rb"\n")
                pc.wait(PROMPT)
            pc.shut_down()
    print("ok: the disk starts alone, and has the language, the keyboard and the time zone")


if __name__ == "__main__":
    main()

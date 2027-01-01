#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Join an imitated Wi-Fi network from the desktop: the panel under the tray's network icon (docs/DRIVER_VM.md).

    driver_vm_wifi_panel.py ISO_ROOT LINUX RAMDISK POOL WORK [--plain] [--screenshots DIR]

ISO_ROOT is what `make iso USER_FEATURES=gui-control-server/test-menu-trace` put together; the compositor then prints
where the icon, the networks and the buttons are. LINUX and RAMDISK are the guest with the access point `toren-test`,
as for driver_vm_wifi.py, and POOL is the encrypted pool of tfs-server's `write_unlock_test_pool` (password `test`).
WORK is a directory for the image and the disk. `make test-driver-vm-wifi-panel` does all of it.

The network is picked with the pointer, a wrong password is told, the right one joins, and the network is remembered,
left, and joined again without the password. The password is nowhere in the clear. With `--plain` POOL is not encrypted
(`TFS_UNLOCK_TEST_POOL_PLAIN`), and the panel must say so beside the box that remembers the network (ADR-0048).
"""
import argparse
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
from toren_qemu import Toren  # noqa: E402

# Everything one change of the panel printed.
PANEL = re.compile(rb"gui-wifi: (\d+) (\d+) (\w+) (\w+) (\S+) (\S+)\s((?s:.*?))gui-wifi-end")
ROW = re.compile(rb"gui-wifi-row: (\d+) (\d+) (\S+) ([^\r\n]*)")
BUTTON = re.compile(rb"gui-wifi-button: (\d+) (\d+) (\S+)")


def image(root, linux, ramdisk, work, names="driver-vm-"):
    """The ordinary system with the guest of the test in it."""
    tree, iso = work / "iso", work / "toren.iso"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.copytree(root, tree)
    programs = tree / "boot/user"
    shutil.copy(linux, programs / f"{names}linux")
    shutil.copy(ramdisk, programs / f"{names}ramdisk")
    entry = ["timeout: 0", "", "/Toren OS (test)", "    protocol: limine", "    path: boot():/boot/kernel",
             "    kaslr: yes", "    randomise_hhdm_base: no", "    cmdline: lang=en keymap=us"]
    entry += [f"    module_path: boot():/boot/user/{file.name}" for file in sorted(programs.iterdir()) if file.is_file()]
    (tree / "boot/limine/limine.conf").write_text("\n".join(entry) + "\n")
    pack(tree, iso)
    return iso


def pack(tree, iso):
    subprocess.run(["xorriso", "-as", "mkisofs", "-quiet", "-R", "-r", "-J", "-b", "boot/limine/limine-bios-cd.bin",
                    "-no-emul-boot", "-boot-load-size", "4", "-boot-info-table", str(tree), "-o", str(iso)], check=True)


class Desktop(Toren):
    """Toren on a disk, encrypted if not `plain`, in a computer that can run the driver VM."""

    def __init__(self, iso, disk, plain):
        self.plain = plain
        super().__init__(str(iso), devices=[
            "-cpu", "max,+svm,+npt", "-device", "pcie-root-port,id=virtio-port",
            "-drive", f"if=none,id=tfs-disk,format=raw,file={disk}",
            "-device", "virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off",
            # A network card of QEMU's own would start the guest at once, and its cable go before Wi-Fi.
            "-nic", "none", "-boot", "order=d"])

    def wait_serial(self, text, timeout=60):
        if text == b"toren:/>" and not self.plain and b"Password: " not in self.transcript:
            super().wait_serial(b"Password: ", timeout)
            self.shell("test")
        super().wait_serial(text, timeout)

    def panel(self, check, timeout=60, after=0):
        """Wait until `check(sign, page, state, note)` is true for what the panel shows now; its rows and buttons."""
        deadline = time.monotonic() + timeout
        while True:
            self.pump()
            found = PANEL.findall(bytes(self.transcript), after)
            if found and check(*(part.decode() for part in found[-1][2:6])):
                places = found[-1][6]
                rows = {name.decode(): (int(x), int(y), label.decode()) for x, y, label, name in ROW.findall(places)}
                buttons = {label.decode(): (int(x), int(y)) for x, y, label in BUTTON.findall(places)}
                return rows, buttons
            if time.monotonic() > deadline:
                raise TimeoutError(f"the panel: {[line[2:6] for line in found[-5:]]}")

    def click(self, x, y):
        if self.cursor is None:
            self.home()
        self.move(x - self.cursor[0], y - self.cursor[1])
        self.button(True)
        self.button(False)

    def write(self, text):
        for letter in text:
            self.key("spc" if letter == " " else letter)


def lit(toren, wanted):
    """Wait until the wallpaper and the dock have their light, or only what is left of it behind a password question
    (ADR-0070, veil.rs): the bottom rows, which the panel does not reach."""
    deadline = time.monotonic() + 20
    while True:
        width, pixels = toren.picture()
        brightest = max(pixels[-40 * 3 * width:])
        if (brightest > 60) == wanted:
            return
        assert time.monotonic() < deadline, f"light {wanted} expected, brightest {brightest}"
        time.sleep(0.5)


def check(toren, picture):
    toren.shell("session --desktop gui-control-server")
    toren.wait_serial(b"gui-launcher: ready", timeout=60)
    # A terminal from the Apps menu, which opens on it: nothing that is typed in the panel may turn up there.
    toren.key("meta_l")
    toren.wait_menu(after=0)
    toren.key("ret")
    toren.wait_serial(b"gui-terminal: ready")
    toren.panel(lambda sign, page, state, note: page == "closed")
    x, y = (int(part) for part in PANEL.findall(bytes(toren.transcript))[-1][:2])
    toren.click(x, y)
    rows, _ = toren.panel(lambda sign, page, state, note: page == "list" and state == "wifi-idle" and note == "-", 120)
    assert list(rows) == ["toren-test"] and rows["toren-test"][2] == "-", rows
    picture("list")
    lit(toren, True)
    print("wifi panel: a click on the icon finds the network, and not the one that hides its name")

    toren.click(*rows["toren-test"][:2])
    warning = "wifi-readable" if toren.plain else "-"
    _, buttons = toren.panel(lambda sign, page, state, note: page == "password" and note == warning)
    if toren.plain:
        for note in ("-", warning):
            seen = len(toren.transcript)
            toren.click(*buttons["wifi-keep"])
            toren.panel(lambda sign, page, state, now, note=note: page == "password" and now == note, after=seen)
        print("wifi panel: the box says that the disk is not encrypted, while it is chosen")
    picture("box")
    toren.write("wrong horse")
    toren.key("ret")
    toren.panel(lambda sign, page, state, note: page == "password" and note == "wifi-wrong", 90)
    print("wifi panel: a wrong password is told, and asked for again")

    toren.write("correct horse")
    picture("password")
    lit(toren, False)
    print("wifi panel: the screen is dark while it asks for the password")
    toren.key("ret")
    started = time.monotonic()
    # Nobody has to wait for it with the panel open.
    toren.key("esc")
    toren.panel(lambda sign, page, state, note: sign == "Joined" and page == "closed", 90)
    print(f"wifi panel: joined {time.monotonic() - started:.1f} s after the password")
    lit(toren, True)
    time.sleep(2)
    seen = len(toren.transcript)
    toren.click(x, y)
    rows, buttons = toren.panel(lambda sign, page, state, note: page == "list" and state == "wifi-joined"
                                and note == "-", after=seen)
    assert rows["toren-test"][2] == "wifi-row-joined", rows
    picture("joined")
    print("wifi panel: the right password joins with the panel closed, and the network is remembered")

    toren.click(*buttons["wifi-leave"])
    rows, _ = toren.panel(lambda sign, page, state, note: sign == "Off" and state == "wifi-idle")
    assert rows["toren-test"][2] == "wifi-row-known", rows
    toren.click(*rows["toren-test"][:2])
    toren.panel(lambda sign, page, state, note: sign == "Joined" and page == "list", 90)
    print("wifi panel: left, and joined again with one click")

    toren.key("esc")
    toren.panel(lambda sign, page, state, note: sign == "Joined" and page == "closed")
    picture("closed")


def main():
    parser = argparse.ArgumentParser()
    for name in ("root", "linux", "ramdisk", "pool", "work"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--plain", action="store_true")
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    disk = args.work / "disk.raw"
    disk.unlink(missing_ok=True)
    subprocess.run([sys.executable, "-I", str(ROOT / "tests/gpt_disk.py"), "sealed", str(disk), str(args.pool)], check=True)
    with Desktop(image(args.root, args.linux, args.ramdisk, args.work), disk, args.plain) as toren:
        def picture(name):
            if args.screenshots:
                path = (args.screenshots / f"{name}.png").resolve()
                toren.qmp("screendump", {"filename": str(path), "format": "png"})

        try:
            check(toren, picture)
        finally:
            (args.work / "serial.log").write_bytes(toren.transcript)
        # `wrong horse` and `correct horse`.
        assert b"horse" not in toren.transcript and b"horse" not in disk.read_bytes(), "a password in the clear"
        print("wifi panel: no password in the log or in the clear on the disk")


if __name__ == "__main__":
    main()

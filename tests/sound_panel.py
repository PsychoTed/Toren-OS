#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Set the volume from the desktop: the panel under the tray's loudspeaker (docs/SOUND.md).

    sound_panel.py ISO_ROOT LINUX RAMDISK WORK [--screenshots DIR]

ISO_ROOT, WORK and the traces are as in driver_vm_wifi_panel.py; LINUX and RAMDISK are the guest for sound. `make test-sound-panel` does all of it.

A second start with the same disk has the volume of the first. The volume is set with the slider, the wheel and the button, a terminal hears the same from `sound`, and the panel follows
what the terminal sets.
"""
import argparse
import re
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
from driver_vm_wifi_panel import image  # noqa: E402
from toren_qemu import Toren  # noqa: E402

PANEL = re.compile(rb"gui-volume: (\d+) (\d+) (\w+) (\d+) (\d+) (\d+) (\d+) (\d+) (\d+)")


class Desktop(Toren):
    def __init__(self, iso, disk):
        super().__init__(str(iso), disk=str(disk), devices=[
            "-cpu", "max,+svm,+npt", "-device", "intel-iommu,intremap=on",
            "-device", "ich9-intel-hda,addr=0x1f.6", "-device", "hda-output,audiodev=ears", "-audiodev", "none,id=ears"])

    def click(self, x, y):
        if self.cursor is None:
            self.home()
        self.move(x - self.cursor[0], y - self.cursor[1])
        self.button(True)
        self.button(False)

    def volume(self, check, timeout=20):
        """Wait until `check(sign, percent, open)` is true for what the panel shows now; its places."""
        deadline = time.monotonic() + timeout
        while True:
            self.pump()
            found = PANEL.findall(bytes(self.transcript))
            if found:
                x, y = int(found[-1][0]), int(found[-1][1])
                sign, percent = found[-1][2].decode(), int(found[-1][3])
                left, right, middle, button_x, button_y = map(int, found[-1][4:])
                if check(sign, percent, right != 0):
                    return (x, y), (left, right, middle), (button_x, button_y)
            if time.monotonic() > deadline:
                raise TimeoutError(f"the volume: {found[-5:]}")


def desktop(toren, expected):
    toren.shell("session --desktop gui-control-server")
    toren.wait_serial(b"gui-launcher: ready", timeout=60)
    return toren.volume(lambda *shown: shown == expected, 60)[0]


def check(toren, picture):
    icon = desktop(toren, ("On", 60, False))
    toren.click(*icon)
    _, (left, right, middle), button = toren.volume(lambda sign, percent, there: there)
    picture("volume")
    toren.click((left + right) // 2, middle)
    toren.volume(lambda sign, percent, there: 48 <= percent <= 52)
    print("sound panel: a click on the icon opens it, and the slider sets the volume")

    toren.click(*button)
    toren.volume(lambda sign, percent, there: sign == "Off")
    picture("off")
    toren.key("ret")
    toren.volume(lambda sign, percent, there: sign == "On" and 48 <= percent <= 52)
    for _ in range(20):
        toren.key("left")
    toren.volume(lambda sign, percent, there: sign == "Off" and percent == 0)
    for _ in range(3):
        toren.key("right")
    toren.volume(lambda sign, percent, there: sign == "On" and percent == 15)
    toren.key("esc")
    toren.volume(lambda sign, percent, there: not there)
    print("sound panel: the button and the keys work, and Esc closes it")

    # The terminal has the same service.
    toren.key("meta_l")
    toren.wait_menu(after=0)
    toren.key("ret")
    toren.wait_serial(b"gui-terminal: ready")
    time.sleep(2)
    for letter in "sound 85":
        toren.key("spc" if letter == " " else letter)
    toren.key("ret")
    toren.volume(lambda sign, percent, there: percent == 85)
    print("sound panel: it follows what a terminal sets")

    toren.click(*icon)
    _, _, button = toren.volume(lambda sign, percent, there: there)
    toren.click(*button)
    toren.volume(lambda sign, percent, there: sign == "Off")
    time.sleep(5)  # it is saved when the user has been still for a second
    toren.pump()


def check_again(toren, _picture):
    desktop(toren, ("Off", 85, False))
    print("sound panel: a new start has the volume of the last one, and sound is off")


def main():
    parser = argparse.ArgumentParser()
    for name in ("root", "linux", "ramdisk", "work"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--screenshots", type=Path)
    args = parser.parse_args()
    args.work.mkdir(parents=True, exist_ok=True)
    iso = image(args.root, args.linux, args.ramdisk, args.work, "driver-vm-sound-")
    disk = args.work / "disk.raw"
    disk.unlink(missing_ok=True)  # Toren makes a new one
    for number, checks in enumerate([check, check_again], 1):
        with Desktop(iso, disk) as toren:
            def picture(name):
                if args.screenshots:
                    path = (args.screenshots / f"{name}.png").resolve()
                    toren.qmp("screendump", {"filename": str(path), "format": "png"})

            try:
                checks(toren, picture)
            finally:
                (args.work / f"serial-{number}.log").write_bytes(toren.transcript)


if __name__ == "__main__":
    main()

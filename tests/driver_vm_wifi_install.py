#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Join an imitated Wi-Fi network while Toren is installed (docs/INSTALLER.md, "The window").

    driver_vm_wifi_install.py ISO_ROOT LINUX RAMDISK WORK [PICTURES]

The first three as for driver_vm_wifi_panel.py. The network `toren-test` is chosen in the installer's window, a wrong
password is told, and the right one joins. The Toren that was installed joins it by itself, without a question. The
password is nowhere in the clear. `make test-driver-vm-wifi-install` does all of it.
"""
import os
import re
import runpy
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
import driver_vm_wifi_panel as panel  # noqa: E402
import gpt_disk  # noqa: E402
import install_beside as beside  # noqa: E402

window = runpy.run_path(str(ROOT / "apps/check-install-toren.py"))
# As in driver_vm_wifi_panel.py: the guest runs in what QEMU has of AMD's virtualization, and there is no cable.
CPU = "max,+svm,+npt"


def join(pc):
    pc.press("toren-test", "ListItem")
    pc.says("Wi-Fi-lösenord: ")
    pc.write("wrong horse")
    pc.key("ret")
    pc.says("Lösenordet stämmer inte.", 90)
    pc.write("correct horse")
    pc.key("ret")
    pc.says("Ansluten till ”toren-test”.", 90)
    print("ok: a wrong password is told, and the right one joins", flush=True)


def without_key(log):
    """The log without the words of the recovery key. One key of 85 has the word that is looked for."""
    return re.sub(rb"(\b\d+\.|\bOrd \d+:) horse\b", b"", log)


def main():
    root, linux, ramdisk, work = map(Path, sys.argv[1:5])
    pictures = Path(sys.argv[5]) if len(sys.argv) > 5 else None
    work.mkdir(parents=True, exist_ok=True)
    disk, before, iso = work / "disk.raw", work / "before.raw", work / "install.iso"
    subprocess.run([sys.executable, "-I", ROOT / "tests/gpt_disk.py", "windows-room", disk], check=True)
    beside.copy(disk, before)
    tree = work / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.copytree(root, tree)
    shutil.copy(linux, tree / "boot/user/driver-vm-linux")
    shutil.copy(ramdisk, tree / "boot/user/driver-vm-ramdisk")
    panel.pack(tree, work / "toren.iso")
    window["first_choice"](work / "toren.iso", window["ENTRY"], iso)
    log = window["install"](iso, disk, before, pictures, join, ["-cpu", CPU, "-nic", "none"], apps=False)
    (work / "install.log").write_bytes(log)
    # What is installed is the system image that is in the installer, with the ordinary guest.
    slot = f"{disk}@@{gpt_disk.partition(disk, window['SLOT_A'])[0] * 512}"
    # The guest for tests is larger, and the image can be almost full. So first an empty archive in the place of the firmware for real cards, which the
    # imitated one does not ask for.
    nothing = work / "no-firmware"
    nothing.write_bytes(subprocess.run(["cpio", "--quiet", "-o", "-H", "newc"], input=b"", check=True, capture_output=True).stdout.ljust(4096, b"\0"))
    for file, name in ((nothing, "driver-vm-firmware"), (linux, "driver-vm-linux"), (ramdisk, "driver-vm-ramdisk")):
        subprocess.run(["mcopy", "-o", "-i", slot, file, f"::/boot/user/{name}"], check=True, env={**os.environ, "MTOOLS_SKIP_CHECK": "1"})
    qemu = ["qemu-system-x86_64", "-M", "q35", "-cpu", CPU, "-m", window["MEMORY"], "-smp", "2"]
    beside.hand.text_first(disk)
    with beside.Machine(work, "disk", qemu, window["virtio"](disk) + ["-device", "VGA"]) as pc:
        pc.unlock()
        pc.type(window["DESKTOP"])
        pc.wait(rb"gui-wifi: \d+ \d+ Joined ", 90)
        log += pc.text()
    print("ok: the installed Toren joins the network by itself", flush=True)
    # With the space: the disk has America/Whitehorse. And `horse` is a word that a recovery key can have, which the log of a test
    # shows with its number: "7. horse" on the page with the words, and "Ord 7: horse" where it is typed back.
    for where, data in (("log", without_key(log)), ("disk", disk.read_bytes())):
        if (at := data.find(b" horse")) >= 0:
            raise SystemExit(f"FAIL the Wi-Fi password is in the clear in the {where}, at {at}: {data[max(at - 80, 0):at + 40]}")
    print("ok: no password in the log or in the clear on the disk", flush=True)


if __name__ == "__main__":
    main()

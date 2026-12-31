#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""A computer with several disks: which one Toren is installed on, and which one it starts with.

    install_disks.py <directory for its files> <ISO> <images of user/foreign-fs> <QEMU and its options...>

Like tests/install_by_hand.py with the ISO of `make iso` and a keyboard. Two disks are at the same SATA controller,
and one is NVMe. In order:

1. `install` shows all three with the names of their volumes. A code without a disk's number, a number that no
   disk has, and Ctrl+C at the plan write nothing.
2. Toren is installed on the second SATA disk. Not one byte of the others changes.
3. The computer starts from it with all three connected, and it uses its own files, although it is not the
   first disk.
4. "Update Toren OS" finds by itself the one disk that has Toren. With Toren on two, it asks which.
5. Two disks with Toren: each start uses the files of the disk that it started from.

Exit status 0 if all is well.
"""
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402
import install_by_hand as hand  # noqa: E402
from install_beside import Machine  # noqa: E402  (its firmware writes nothing to a disk)
from install_by_hand import PROMPT, say  # noqa: E402

UPDATE_ENTRY = "Update Toren OS"


def games(disk, images):
    """Two partitions, as another system leaves them: NTFS and FAT32, each with a name."""
    with open(disk, "wb") as f:
        f.truncate(3 << 30)
    ntfs, fat = gpt_disk.unpack(images, "ntfs"), gpt_disk.unpack(images, "fat32")
    gpt_disk.sgdisk("-o", "-n", "1:2048:+1G", "-t", "1:0700", "-c", "1:Basic data partition",
                    "-n", "2:0:+512M", "-t", "2:0700", disk)
    with open(disk, "r+b") as f:
        for number, data in ((1, ntfs), (2, fat)):
            f.seek(gpt_disk.partition(disk, number)[0] * gpt_disk.SECTOR)
            f.write(data)


def photos(disk, images):
    """exFAT on the whole disk, without a partition table."""
    with open(disk, "wb") as f:
        f.write(gpt_disk.unpack(images, "exfat"))
        f.truncate(2 << 30)


def computer(disks, first=None, iso=None):
    """`disks`: two at SATA and one NVMe. The computer starts from the one with number `first`, or from the CD."""
    options = hand.cd(iso) if iso else []
    for number, disk in enumerate(disks):
        kind = "nvme,serial=TOREN0009" if number == 2 else f"ide-hd,bus=ide.{number}"
        options += ["-drive", f"if=none,id=disk{number},format=raw,file={disk}",
                    "-device", f"{kind},drive=disk{number}" + (",bootindex=0" if number == first else "")]
    return options


def refused(pc, line, why):
    pc.type(line)
    pc.wait(why)
    pc.wait(PROMPT)


def main():
    out, iso, images = (Path(a) for a in sys.argv[1:4])
    qemu = sys.argv[4:]
    config = hand.menu(iso, out)
    names = [line[1:].strip() for line in config.splitlines() if line.startswith("/")]
    first, target, third = disks = [out / f"{name}.raw" for name in ("games", "target", "photos")]
    games(first, images)
    photos(third, images)
    with open(target, "wb") as f:
        f.truncate(2 << 30)
    sums = [hand.Inside.sum(disk) for disk in disks]

    def check(pc, *numbers):
        for number in numbers:
            if hand.Inside.sum(disks[number]) != sums[number]:
                raise SystemExit(f"FAIL {pc.name}: {disks[number].name} changed")
        say(f"ok: {pc.name}: not one byte changed on the other disks")

    with Machine(out, "cancel", qemu, computer(disks, iso=iso)) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("install")
        pc.wait(rb'(?s)Disk 1: QEMU HARDDISK.*?1: Microsoft basic data, 1\.0 GiB "Basic data partition", NTFS, named "TORENTEST"')
        pc.wait(rb'2: Microsoft basic data, 512 MiB, FAT, named "TORENTEST"')
        pc.wait(rb"(?s)Disk 2: QEMU HARDDISK.*?partition table: none")
        pc.wait(rb'(?s)Disk 3: QEMU NVMe Ctrl.*?the whole disk, exFAT, named "TORENTEST"')
        pc.wait(rb"This computer has 3 disks\. Nothing has been written\.")
        if b"type this code" in pc.text():
            raise SystemExit("FAIL a code before a disk was chosen")
        pc.wait(PROMPT)
        refused(pc, "install 4", rb"there is no disk 4: nothing was written")
        pc.type("install 1")
        code = pc.wait(rb"type this code[^\n]*\n\s*install 1 ([A-Z2-9]{4})\n")[1].decode()
        pc.wait(PROMPT)
        refused(pc, f"install {code}", rb"Say which one, with its number before the code")
        pc.type(f"install 1 {code}")
        pc.wait(rb"Enter: 1\): ")
        pc.type("2")
        while b"encrypt" not in (found := pc.wait(rb"Enter: (1|all)\): |not encrypted"))[0]:
            pc.type("")
        pc.key("ctrl-c")
        pc.wait(rb"cancelled: nothing was written")
        pc.wait(PROMPT)
        pc.shut_down()
        check(pc, 0, 1, 2)

    with Machine(out, "installer", qemu, computer(disks, iso=iso)) as pc:
        pc.choose(names, hand.ENTRY)
        hand.install(pc, False, disk=2)
        if not re.search(rb"Disk 2: QEMU HARDDISK \(2\.0 GiB\)\n", pc.text()):
            raise SystemExit("FAIL the plan does not name the disk")
        pc.shut_down()
        check(pc, 0, 2)

    def start(name, number, line, answer=rb""):
        """Start from a disk, with the others connected, and type `line`."""
        with Machine(out, name, qemu, computer(disks, first=number)) as pc:
            pc.unlock()
            pc.type(line)
            pc.wait(answer)
            pc.wait(PROMPT)
            pc.shut_down()
            return pc

    pc = start("first", 1, "write /a.txt on the second disk")
    check(pc, 0, 2)

    with Machine(out, "update", qemu, computer(disks, iso=iso)) as pc:
        pc.choose(names, UPDATE_ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("update")
        pc.wait(rb"Disk 2: QEMU HARDDISK")
        pc.wait(rb"\n\s*update 2 [A-Z2-9]{4}\n")
        pc.wait(PROMPT)
        pc.shut_down()
        check(pc, 0, 2)

    # The same system and files on the NVMe disk, but its partitions are its own.
    subprocess.run(["cp", "--sparse=always", target, third], check=True)
    gpt_disk.sgdisk("-G", third)
    with Machine(out, "update-two", qemu, computer(disks, iso=iso)) as pc:
        pc.choose(names, UPDATE_ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("update")
        pc.wait(rb"This computer has 3 disks\. Nothing has been written\.")
        pc.wait(PROMPT)
        pc.type("update 3")
        pc.wait(rb"\n\s*update 3 [A-Z2-9]{4}\n")
        pc.wait(PROMPT)
        pc.shut_down()
    start("third", 2, "write /b.txt on the third disk")
    start("second", 1, "cat /b.txt", rb"no such file or directory")
    start("third-again", 2, "cat /b.txt", rb"\non the third disk\n")
    say("ok: each start uses the files of the disk that it started from")


if __name__ == "__main__":
    main()

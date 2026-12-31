#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Partitions that a person makes in the installer, before and beside Toren.

    install_partitions.py <directory for its files> <ISO> <QEMU and its options...>

Like tests/install_by_hand.py with the ISO of `make iso` and a keyboard. In order, on one disk:

1. What cannot be done says why, and Ctrl+C at the plan writes nothing.
2. A table, a partition with exFAT, one with FAT32, an empty one for Linux that is taken away again, and one with FAT32
   that gets exFAT instead. `sgdisk`, `fsck.exfat` and `fsck.fat` find nothing wrong.
3. A change that was cut off between the table's two copies is undone by `install repair`.
4. Toren is installed in what is left, and starts. The two partitions have not one byte changed.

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

MIB = 1 << 20
SIZE = 5 << 30


def fail(why):
    raise SystemExit(f"FAIL {why}")


def run(*args):
    done = subprocess.run([str(a) for a in args], capture_output=True, text=True)
    if done.returncode:
        fail(f"{' '.join(map(str, args))}: {done.stdout}{done.stderr}")
    return done.stdout


def content(disk, number, to):
    """Copy a partition's bytes out."""
    first, last = gpt_disk.partition(disk, number)[:2]
    with open(disk, "rb") as f, open(to, "wb") as t:
        f.seek(first * gpt_disk.SECTOR)
        left = (last + 1 - first) * gpt_disk.SECTOR
        t.truncate(left)
        at = 0
        while at < left:
            data = f.read(min(MIB, left - at))
            if data.strip(b"\0"):
                t.seek(at)
                t.write(data)
            at += len(data)
    return to


def refused(pc, line, why):
    pc.type(line)
    pc.wait(why)
    pc.wait(rb"Nothing was written")
    pc.wait(PROMPT)


def change(pc, line, plan, code=True):
    """Type `line`, and the code under the plan, or Ctrl+C."""
    pc.type(line)
    pc.wait(rb"This is what will happen")
    pc.wait(plan)
    typed = pc.wait(rb"Type the code ([A-Z2-9]{4}) to begin[^\n]*: ")[1].decode()
    if not code:
        pc.key("ctrl-c")
        pc.wait(rb"cancelled: nothing was written")
    else:
        pc.type("AAAA" if typed != "AAAA" else "BBBB")
        pc.wait(rb"That is not the code\.")
        pc.type(typed)
        pc.wait(rb"installer: done\n", 120)
    pc.wait(PROMPT)


def main():
    out, iso = (Path(a) for a in sys.argv[1:3])
    qemu = sys.argv[3:]
    names = [line[1:].strip() for line in hand.menu(iso, out).splitlines() if line.startswith("/")]
    disk = out / "disk.raw"
    with open(disk, "wb") as f:
        f.truncate(SIZE)
        f.seek(100 * MIB)
        f.write(b"\xa5" * MIB)  # no blank disk
    drive = ["-drive", f"if=none,id=disk0,format=raw,file={disk}", "-device", "ide-hd,bus=ide.0,drive=disk0"]
    before = hand.Inside.sum(disk)

    with Machine(out, "refused", qemu, hand.cd(iso) + drive) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("install partitions")
        pc.wait(rb"install new 100 exfat Games")
        pc.wait(PROMPT)
        refused(pc, "install new 1 exfat Games", rb"has no partition table that can be used")
        refused(pc, "install delete 1", rb"has no partition table that can be used")
        refused(pc, "install repair", rb"not one that can be repaired")
        change(pc, "install empty", rb"Erased: everything on the disk", code=False)
        pc.shut_down()
    if hand.Inside.sum(disk) != before:
        fail("a refused or cancelled change wrote to the disk")
    say("ok: nothing written when refused or cancelled")

    with Machine(out, "partitions", qemu, hand.cd(iso) + drive) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        change(pc, "install empty", rb"Created: a partition table without partitions")
        refused(pc, "install new 100 exfat", rb"no free space on the disk is that large")
        refused(pc, "install new 20m fat32", rb"too small for FAT32")
        refused(pc, "install new 1 exfat much too long", rb"at most 11 characters")
        change(pc, "install new 1 exfat Games", rb'Created: a partition of 1\.0 GiB, exFAT, named "Games"')
        change(pc, "install new 600m fat32 photos", rb'Created: a partition of 600 MiB, FAT32, named "photos"')
        change(pc, "install new 100m linux", rb"Created: an empty partition of 100 MiB, for Linux")
        change(pc, "install delete 3", rb"Erased: partition 3, Linux filesystem, 100 MiB")
        refused(pc, "install format 7 exfat", rb"there is no such partition")
        change(pc, "install format 2 exfat Photos", rb'Erased: everything in partition 2, [^\n]*FAT, named "PHOTOS"')
        change(pc, "install format 2 fat32 photos", rb'Erased: everything in partition 2, [^\n]*exFAT, named "Photos"')
        pc.type("install")
        pc.wait(rb'1: Microsoft basic data, 1\.0 GiB "Basic data partition", exFAT, named "Games"')
        pc.wait(rb'2: Microsoft basic data, 600 MiB "Basic data partition", FAT, named "PHOTOS"')
        pc.wait(rb"free space: 3\.4 GiB")
        pc.wait(PROMPT)
        pc.shut_down()
    run("sgdisk", "-v", disk)
    files = [content(disk, number, out / f"part{number}.raw") for number in (1, 2)]
    for tool, file in zip(("fsck.exfat", "fsck.fat"), files):
        run(tool, "-n", file)
    sums = [hand.Inside.sum(file) for file in files]
    say("ok: sgdisk and fsck find nothing wrong")

    # As after a power cut: the second copy of the table has a partition that the first has not.
    with open(disk, "rb") as f:
        primary = f.read(MIB)
    run("sgdisk", "-n", "3:0:+100M", disk)
    with open(disk, "r+b") as f:
        f.write(primary)
    with Machine(out, "repair", qemu, hand.cd(iso) + drive) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        refused(pc, "install delete 1", rb"`install repair` finishes or undoes it")
        change(pc, "install repair", rb"Repaired: the partition table")
        pc.type("install")
        pc.wait(rb"partition table: GPT, 2 partition\(s\)")
        # `hand.install` waits for the prompt itself.
        hand.install(pc, False)
        pc.shut_down()
    if "Problem" in (said := run("sgdisk", "-v", disk)) or not re.search(r"No problems found", said):
        fail(said)

    with Machine(out, "start", qemu, drive) as pc:
        pc.unlock()
        pc.type("write /a.txt beside the others")
        pc.wait(PROMPT)
        pc.type("cat /a.txt")
        pc.wait(rb"\nbeside the others\n")
        pc.wait(PROMPT)
        pc.shut_down()
    for number, file, before in zip((1, 2), files, sums):
        if hand.Inside.sum(content(disk, number, file)) != before:
            fail(f"partition {number} changed")
    say("ok: Toren is beside the partitions, and has not changed them")


if __name__ == "__main__":
    main()

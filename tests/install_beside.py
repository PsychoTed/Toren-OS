#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Install Toren beside another system, in free space of a chosen size (docs/INSTALLER.md, mode B).

    install_beside.py <directory for its files> <ISO> <QEMU and its options...>

Like tests/install_by_hand.py with the ISO of `make iso` and a keyboard, on a disk laid out as Windows
leaves it when its partition was made smaller (`gpt_disk.py windows-room`). In order:

1. The plan is shown, and Ctrl+C there leaves every byte as it was.
2. The disk now looks as if an installation had lost its power while it wrote the table's second copy.
   Toren is installed all the same, in 3 of the 5 GiB. Every byte outside its own partitions and the
   table is as it was, and so are the other partitions' entries.
3. The disk starts alone, is unlocked, and keeps a file.
4. With the first copy of the table as it was before (the power went between the two), `install`
   offers to finish that, and the disk is then byte for byte as after 2.
5. "Update Toren OS" puts a new version in the other slot, and the start menu starts it.

Exit status 0 if all is well. The firmware's variables are in a file of their own (OVMF_CODE, OVMF_VARS):
without one OVMF writes them to the other system's EFI system partition.
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402
import install_by_hand as hand  # noqa: E402
from install_by_hand import PROMPT, say, virtio  # noqa: E402

CODE = os.environ.get("OVMF_CODE", "/usr/share/OVMF/OVMF_CODE_4M.fd")
VARS = os.environ.get("OVMF_VARS", "/usr/share/OVMF/OVMF_VARS_4M.fd")
SECTOR = gpt_disk.SECTOR
GIB = 1 << 30
SIZE = 3
# Where Toren's partitions must be: the free places of the table, in this order.
ESP, TOREN, SLOT_A, SLOT_B = 4, 6, 7, 8
TABLE = 34 * SECTOR


class Machine(hand.Machine):
    """Each start with a firmware that has never seen the disk."""

    def __init__(self, out, name, qemu, devices):
        shutil.copy(VARS, out / "vars.fd")
        super().__init__(out, name, [
            *qemu, "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={CODE}",
            "-drive", f"if=pflash,format=raw,unit=1,file={out / 'vars.fd'}",
        ], devices)


def copy(disk, to):
    subprocess.run(["cp", "--sparse=always", disk, to], check=True)
    return to


def same(one, other, skip=()):
    """Whether two images are equal outside the byte ranges `skip`, which are in order."""
    size = one.stat().st_size
    ends = [(0, 0), *skip, (size, size)]
    with open(one, "rb") as a, open(other, "rb") as b:
        for (_, at), (end, _) in zip(ends, ends[1:]):
            a.seek(at)
            b.seek(at)
            while at < end:
                length = min(end - at, 4 << 20)
                if a.read(length) != b.read(length):
                    return False
                at += length
    return size == other.stat().st_size


def entries(disk):
    """The raw entries of the first copy of the table."""
    with open(disk, "rb") as f:
        f.seek(2 * SECTOR)
        return [f.read(128) for _ in range(128)]


def half_written(disk):
    """One of Toren's entries in the second copy, whose header is still the old one."""
    entry = bytearray(entries(disk)[0])
    entry[:16] = bytes.fromhex("0debfe7447dc76498aabae87b2058072")
    entry[32:48] = (GIB // SECTOR).to_bytes(8, "little") + (2 * GIB // SECTOR - 1).to_bytes(8, "little")
    with open(disk, "r+b") as f:
        f.seek(disk.stat().st_size - 33 * SECTOR + (TOREN - 1) * 128)
        f.write(entry)


def check(disk, before):
    """The disk after the installation against the one before it."""
    text = subprocess.run(["sgdisk", "-v", disk], capture_output=True, text=True).stdout
    if "No problems found" not in text:
        raise SystemExit(f"FAIL sgdisk: {text}")
    start = GIB // SECTOR
    for number, mib in ((ESP, 64), (SLOT_A, 256), (SLOT_B, 256), (TOREN, SIZE * 1024 - 576)):
        first, last, _ = gpt_disk.partition(disk, number)
        if first != start or (last + 1 - first) * SECTOR != mib << 20:
            raise SystemExit(f"FAIL partition {number} is at {first}..{last}, not {mib} MiB from {start}")
        start = last + 1
    new = {n - 1 for n in (ESP, TOREN, SLOT_A, SLOT_B)}
    for slot, (old, now) in enumerate(zip(entries(before), entries(disk))):
        if (old != now) != (slot in new):
            raise SystemExit(f"FAIL entry {slot + 1} of the partition table")
    size = disk.stat().st_size
    if not same(disk, before, [(SECTOR, TABLE), (GIB, (1 + SIZE) * GIB), (size - 33 * SECTOR, size)]):
        raise SystemExit("FAIL a byte outside Toren's partitions changed")
    say("ok: the other partitions, their entries and the free space are as they were")


def main():
    out, iso = Path(sys.argv[1]), Path(sys.argv[2])
    qemu = sys.argv[3:]
    config = hand.menu(iso, out)
    names = [line[1:].strip() for line in config.splitlines() if line.startswith("/")]
    disk, before = out / "disk.raw", out / "before.raw"
    gpt_disk.windows_room(disk)
    copy(disk, before)
    installer = virtio(disk) + hand.cd(iso)

    with Machine(out, "cancel", qemu, installer) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("install")
        pc.wait(rb'3: Microsoft basic data, .* "Basic data partition"')
        pc.wait(rb"There is 5\.0 GiB of free space on this disk")
        code = pc.wait(rb"\n\s*install ([A-Z2-9]{4})\n")[1].decode()
        pc.wait(PROMPT)
        pc.type(f"install {code}")
        pc.wait(rb"Where should Toren be\?")
        pc.wait(rb"Enter: 1\): ")
        pc.type("")
        for wrong in ("6", "1", "x"):
            pc.wait(rb"GiB, 2 to 5 \(Enter: all\): ")
            pc.type(wrong)
        pc.wait(rb"GiB, 2 to 5 \(Enter: all\): ")
        pc.type(str(SIZE))
        pc.wait(rb"Enter: 1\): ")
        pc.type("2")
        pc.wait(rb"Created: Toren OS, 3\.0 GiB, not encrypted")
        pc.wait(rb"Not changed: the 4 partition")
        pc.wait(rb"nothing is written\): ")
        pc.type("nope")
        pc.wait(rb"not the code")
        pc.wait(rb"nothing is written\): ")
        pc.key("ctrl-c")
        pc.wait(rb"cancelled: nothing was written")
        pc.wait(PROMPT)
        pc.shut_down()
    if not same(disk, before):
        raise SystemExit("FAIL a cancelled installation changed the disk")
    say("ok: a cancelled installation changed nothing")

    half_written(disk)
    with Machine(out, "installer", qemu, installer) as pc:
        pc.choose(names, hand.ENTRY)
        hand.install(pc, False, str(SIZE))
        # The firmware may have made it whole before Toren started.
        mended = b"second copy is made like the first again" in pc.text()
        say(f"the half-written table was mended by {'Toren' if mended else 'the firmware'}")
        pc.shut_down()
    check(disk, before)

    half = copy(disk, out / "half.raw")
    with open(before, "rb") as f, open(half, "r+b") as to:
        to.write(f.read(TABLE))
    with Machine(out, "finish", qemu, virtio(half) + hand.cd(iso)) as pc:
        pc.choose(names, hand.ENTRY)
        pc.wait(PROMPT, 150)
        pc.type("install")
        pc.wait(rb"was cut off at its last step")
        code = pc.wait(rb"\n\s*install ([A-Z2-9]{4})\n")[1].decode()
        pc.wait(PROMPT)
        pc.type(f"install {code}")
        pc.wait(rb"installer: done\. The installation is finished")
        pc.wait(PROMPT)
        pc.type("install")
        pc.wait(rb"it has Toren already")
        pc.wait(PROMPT)
        pc.shut_down()
    if not same(half, disk):
        raise SystemExit("FAIL the finished disk is not the installed one")
    half.unlink()
    say("ok: a table that was cut off between its copies is finished")

    with Machine(out, "first", qemu, virtio(disk)) as pc:
        pc.unlock()
        pc.type("write /a.txt beside another")
        pc.wait(PROMPT)
        pc.shut_down()

    with Machine(out, "update", qemu, installer) as pc:
        pc.choose(names, "Update Toren OS")
        pc.wait(PROMPT, 150)
        pc.type("update")
        code = pc.wait(rb"\n\s*update ([A-Z2-9]{4})\n")[1].decode()
        pc.wait(PROMPT)
        pc.type(f"update {code}")
        pc.wait(rb"installer: done\. The new version is on the disk", 180)
        pc.wait(PROMPT)
        pc.shut_down()
    with Machine(out, "trial", qemu, virtio(disk)) as pc:
        pc.wait(rb"new version \(not tried\)")
        pc.wait(rb"Booting automatically")
        pc.key("down")
        pc.key("ret")
        pc.wait(rb"this is a new version of Toren OS, started for a try", 150)
        pc.unlock()
        pc.type("cat /a.txt")
        pc.wait(rb"\nbeside another\n")
        pc.wait(rb"the new version works and is the usual one from now on", 120)
        pc.type("")
        pc.wait(PROMPT)
        pc.shut_down()
    copy_of = [gpt_disk.partition(before, n)[:2] for n in (1, 2, 3, 5)]
    with open(disk, "rb") as a, open(before, "rb") as b:
        for first, last in copy_of:
            a.seek(first * SECTOR)
            b.seek(first * SECTOR)
            if a.read((last + 1 - first) * SECTOR) != b.read((last + 1 - first) * SECTOR):
                raise SystemExit("FAIL another system's partition changed")
    say("ok: started alone, updated, and the other partitions are still as they were")
    return 0


if __name__ == "__main__":
    sys.exit(main())

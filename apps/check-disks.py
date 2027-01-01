#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Change disks from the desktop of a running Toren with the app Disks (ADR-0078, docs/INSTALLER.md, "Disks in the running
system"), on disk images: one that Toren runs from, one laid out as Windows leaves it, and an empty one.

`changes`
1. The partition that Toren runs from cannot be chosen, and its disk not be emptied.
2. A plan is written only after its code has been typed behind Ctrl+Alt+Del, where the lines are the plan's. Before that, and
   after a wrong code, not one byte of any disk has changed. Each write then goes to the partition table or the new
   partition, and the table is the one that was planned.
3. The program that writes tries what it must not be able to (user/disk-manager/src/guard.rs), before the first change and
   after it: without the key to the table, with another disk's, and with the right one where Toren runs from.
4. The power goes after each single write (QEMU keeps a list of them). There is always a whole copy of the table, with the
   partitions from before a step or after it.
`repair`
5. Two disks as the power left them, one with the first copy half written and one with only the second one new. Disks makes
   both whole.
`trouble`
6. A window that is closed takes its question with it.
7. The disk is changed by somebody else, or is pulled out, between the plan and the code: nothing is written.
8. The program that writes dies between two changes. The table is whole, no partition server has kept the key, and the
   window can be opened again and change a disk.
`swap`
9. Toren without a swap partition gets one from the free space on its disk, and uses it at once. Then no second one is offered.
`desktop`, only by name, with an ISO that has gui-control-server/test-trace:
10. The desktop dies while a question is open. Nothing is written, and the next desktop can ask again.

Needs an ISO with the test features that .github/workflows/apps.yml builds.

Usage: check-disks.py ISO [--pictures FOLDER] [changes|repair|trouble|swap|desktop ...]
"""
import argparse
import importlib.util
import re
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT / "apps"), str(ROOT / "tests")]
import gpt_disk  # noqa: E402
import install_beside as beside  # noqa: E402
from install_by_hand import virtio  # noqa: E402

SPEC = importlib.util.spec_from_file_location("check_install_toren", ROOT / "apps/check-install-toren.py")
install = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(install)

APP = "disks"
SECTOR = 512
MODEL = "QEMU NVMe"
TABLE = 34 * SECTOR
DATA = "Files, "
# On the disk that Toren runs from: its files, and the swap partition.
OWN = [3, 4]
# The lines of the view (`toren_ask::disk`).
WHICH, EMPTY, DELETE, FORMAT, NEW, REPAIR = range(6)


class Disks:
    """The three images, and how they were."""

    def __init__(self, out):
        self.own, self.windows, self.empty = (out / f"{name}.raw" for name in ("own", "windows", "empty"))
        self.log = out / "writes.log"
        gpt_disk.build(str(self.own), False, swaps=True)
        self.outside = gpt_disk.outside_sha(self.own, OWN)
        gpt_disk.windows_room(self.windows)
        with open(self.empty, "wb") as file:
            file.truncate(1 << 30)
        self.keep()

    def keep(self):
        self.before = {disk: beside.copy(disk, disk.with_suffix(".before")) for disk in (self.windows, self.empty)}

    def options(self):
        """Windows' disk is an NVMe, whose writes are also kept one by one in `log`."""
        self.log.write_bytes(b"")
        return [*virtio(self.own),
                "-blockdev", f"driver=file,filename={self.windows},node-name=image",
                "-blockdev", f"driver=file,filename={self.log},node-name=log",
                "-blockdev", "driver=blklogwrites,file=image,log=log,node-name=windows",
                "-device", "nvme,id=nvme,serial=windows,drive=windows",
                "-drive", f"if=none,id=empty,format=raw,file={self.empty}", "-device", "ide-hd,drive=empty", "-boot", "d"]

    def unchanged(self, when, *disks):
        for disk in disks or self.before:
            if not beside.same(disk, self.before[disk]):
                raise SystemExit(f"FAIL {disk.name} changed {when}")
        if gpt_disk.outside_sha(self.own, OWN) != self.outside:
            raise SystemExit(f"FAIL something beside Toren changed on its own disk {when}")


def writes(log):
    """What QEMU's blklogwrites kept: (sector, bytes) of each write, in order."""
    with open(log, "rb") as file:
        magic, _, count, size = struct.unpack("<QQQI", file.read(28))
        if magic != 0x6a736677736872:
            raise SystemExit("FAIL there is no list of writes")
        at = size
        for _ in range(count):
            file.seek(at)
            sector, sectors, flags, _ = struct.unpack("<QQQQ", file.read(32))
            at += size
            if flags & 4:
                raise SystemExit("FAIL something was discarded")
            if sectors:
                file.seek(at)
                yield sector * size // SECTOR, file.read(sectors * size)
                at += sectors * size


def table(file, header):
    """The entries of the copy whose header is in this sector, or None if it is not whole."""
    file.seek(header * SECTOR)
    head = bytearray(file.read(SECTOR))
    crc, = struct.unpack_from("<I", head, 16)
    head[16:20] = bytes(4)
    array, count, size, entries = struct.unpack_from("<QIII", head, 72)
    if head[:8] != b"EFI PART" or zlib.crc32(head[:92]) != crc or count * size > 1 << 20:
        return None
    file.seek(array * SECTOR)
    data = file.read(count * size)
    return data if zlib.crc32(data) == entries else None


def cuts(disks, out, new):
    """The disk as the power would leave it after each write. Returns two that must be repaired: with the first copy half
    written, and with only the second one new."""
    size = disks.windows.stat().st_size // SECTOR
    zones = [(0, 34), (size - 33, size), new]
    disk = beside.copy(disks.before[disks.windows], out / "cut.raw")
    with open(disk, "r+b") as file:
        whole = {table(file, 1)}
        states, seen, broken = 0, [], {}
        for sector, data in writes(disks.log):
            end = sector + len(data) // SECTOR
            if not any(first <= sector and end <= last for first, last in zones):
                raise SystemExit(f"FAIL sectors {sector} to {end - 1} were written, which nobody asked for")
            file.seek(sector * SECTOR)
            file.write(data)
            if sector >= 34 and end <= size - 33:
                continue
            states += 1
            first, second = table(file, 1), table(file, size - 1)
            if first is None and second is None:
                raise SystemExit(f"FAIL no copy of the table is whole after write {states}")
            seen.append((first, second))
            if first == second:
                whole.add(first)
            kind = "half" if first is None else "second" if None not in (first, second) and first != second else None
            if kind and kind not in broken:
                file.flush()
                broken[kind] = beside.copy(disk, out / f"{kind}.raw")
    if any(copy not in whole for pair in seen for copy in pair if copy is not None):
        raise SystemExit("FAIL a copy of the table has partitions that were neither there nor planned")
    if not beside.same(disk, disks.windows):
        raise SystemExit("FAIL the list of writes does not make the disk that Toren left")
    disk.unlink()
    if len(whole) != 3 or set(broken) != {"half", "second"}:
        raise SystemExit(f"FAIL {len(whole)} tables instead of 3, and only {set(broken)} to repair")
    print(f"ok: the table is safe if the power goes after any of its {states} writes", flush=True)
    return broken["half"], broken["second"]


class Window(install.Window):
    def open_disks(self):
        self.shell("session --desktop gui-control-server")
        self.wait_serial(b"gui-launcher: ready", 90)
        self.open(APP)
        self.home()
        return self.says("Choose a line", 60)

    def close(self):
        """The button in the window's title bar."""
        self.point(837, -20)
        self.button(True)
        self.button(False)
        time.sleep(3)

    def guard(self, when, count=1, least=20):
        """What the engine tried and must not have been able to do."""
        found = []
        deadline = time.monotonic() + 30
        while len(found) < count and time.monotonic() < deadline:
            self.pump()
            found = re.findall(rb"guard %s: (\d+) disks, (\d+) refused, (\d+) wrong" % when, self.text())
        if len(found) < count or any(int(wrong) or int(refused) < least for _, refused, wrong in found):
            raise SystemExit(f"FAIL the guard {when}: {found}")
        print(f"ok: {found[-1][1].decode()} forbidden changes were refused {when.decode()}", flush=True)

    def view(self):
        """Ctrl+Alt+Del: the lines of the plan and its code, as they are drawn there."""
        mark = len(self.transcript)
        self.key("ctrl", "alt", "delete")
        self.wait_serial(b"gui-plan: code ", 30, mark)
        self.wait_serial(b"\n", 30, self.transcript.index(b"gui-plan: code ", mark))
        lines = re.findall(r"gui-plan: (\S+) (.*)", bytes(self.transcript[mark:]).decode())
        time.sleep(1)  # It takes no key during the first half second.
        return [f"{what} {text}".strip() for what, text in lines[:-1]], lines[-1][1].strip()

    def allow(self, code):
        self.write(code.lower())
        self.key("ret")


def plan(pc):
    """One partition goes, and a new one comes where there was free space."""
    pc.press(MODEL, "ListItem")
    pc.press(DATA, "ListItem")
    pc.press("Delete")
    pc.press("Free", "ListItem")
    pc.press("New partition")
    pc.write("1")
    pc.press("Name: ")
    pc.write("games")
    pc.press("OK")
    pc.keep("disks-1-plan")
    pc.press("Next")
    pc.says("The button does nothing to the disk yet")
    pc.keep("disks-2-check")
    ask(pc)


def ask(pc):
    pc.press("Change the disk")
    pc.says("Press Ctrl+Alt+Del")


def allowed(pc, what):
    lines, code = pc.view()
    if [int(line.split(" ")[0]) for line in lines] != what:
        raise SystemExit(f"FAIL the view shows {lines}")
    pc.allow(code)
    return lines


def changes(iso, out, pictures):
    disks = Disks(out)
    with Window(iso, devices=disks.options()) as pc:
        pc.pictures = pictures
        pc.open_disks()
        # Three of them for the swap partition, which is in use like the files.
        pc.guard(b"at the start", least=30)
        disks.unchanged("while the forbidden was tried")
        pc.press("Toren’s files", "ListItem")
        nodes = pc.says("Toren runs from this")
        for name in ("New partition", "Format", "Delete", "Empty the whole disk"):
            if not any(n.name == name and "disabled" in n.flags for n in nodes):
                raise SystemExit(f"FAIL {name} can be pressed for what Toren runs from")
        pc.keep("disks-0-own")
        plan(pc)
        lines, code = pc.view()
        pc.keep("disks-3-view")
        if lines != [f"{WHICH} 3 QEMU NVMe Ctrl, 8.0 GiB", f"{DELETE} 3: 907 MiB", f'{NEW} 1.0 GiB, exFAT, "games"']:
            raise SystemExit(f"FAIL the view shows {lines}")
        pc.allow("AAAA" if code != "AAAA" else "BBBB")
        time.sleep(2)
        disks.unchanged("before the code was typed")
        pc.allow(code)
        pc.says("The disk is changed", 60)
        pc.keep("disks-4-done")
        pc.guard(b"after a change")
        pc.press("To the disks")
        pc.says("games")
        disks.unchanged("when another one was", disks.empty)
    text = subprocess.run(["sgdisk", "-v", disks.windows], capture_output=True, text=True).stdout
    first, last, kind = gpt_disk.partition(disks.windows, 3)
    if "No problems found" not in text or not kind.startswith("EBD0A0A2") or last + 1 - first != 1 << 21:
        raise SystemExit(f"FAIL the new partition is {first}..{last}, {kind}: {text}")
    with open(disks.windows, "rb") as file:
        file.seek(first * SECTOR + 3)
        if file.read(8) != b"EXFAT   ":
            raise SystemExit("FAIL there is no exFAT in the new partition")
    print("ok: only what was planned is written, and only after its code", flush=True)
    return cuts(disks, out, (first, last + 1))


def repair(iso, out, pictures, broken):
    disks = Disks(out)
    disks.windows, disks.empty = broken
    disks.keep()
    with Window(iso, devices=disks.options()) as pc:
        pc.pictures = pictures
        pc.open_disks()
        pc.guard(b"at the start", least=10)
        for model in (MODEL, "QEMU HARDDISK"):
            pc.press(model, "ListItem")
            pc.says("The two copies of the partition table are not the same")
            pc.press("Repair the partition table")
            pc.keep("disks-5-repair")
            pc.press("Next")
            ask(pc)
            disks.unchanged("before the repair was allowed", disks.empty)
            allowed(pc, [WHICH, REPAIR])
            pc.says("The disk is changed", 60)
            pc.press("To the disks")
            pc.says("Choose a line")
    for disk in broken:
        text = subprocess.run(["sgdisk", "-v", disk], capture_output=True, text=True).stdout
        if "No problems found" not in text:
            raise SystemExit(f"FAIL {disk.name}: {text}")
        size = disk.stat().st_size
        if not beside.same(disk, disks.before[disk], [(0, TABLE), (size - 33 * SECTOR, size)]):
            raise SystemExit(f"FAIL the repair of {disk.name} changed more than the table")
    print("ok: what a power cut leaves is repaired", flush=True)


def trouble(iso, out, pictures):
    disks = Disks(out)
    with Window(iso, devices=disks.options()) as pc:
        pc.pictures = pictures
        pc.open_disks()
        plan(pc)
        pc.close()
        mark = len(pc.transcript)
        pc.key("ctrl", "alt", "delete")
        time.sleep(3)
        pc.pump()
        if b"gui-plan: " in pc.transcript[mark:]:
            raise SystemExit("FAIL a window that was closed still asks")
        pc.key("esc")
        time.sleep(1)
        disks.unchanged("though its window was closed")
        print("ok: a closed window asks nothing", flush=True)

        pc.open(APP)
        pc.home()
        plan(pc)
        lines, code = pc.view()
        subprocess.run(["sgdisk", "-c", "5:Somebody", disks.windows], check=True, stdout=subprocess.DEVNULL)
        disks.keep()
        pc.allow(code)
        pc.says("The disk was not changed as planned", 60)
        disks.unchanged("after somebody else had changed it")
        print("ok: a disk that changed meanwhile is left alone", flush=True)

        pc.press("Begin again")
        pc.press("QEMU HARDDISK", "ListItem")
        pc.press("Empty the whole disk")
        pc.press("Next")
        ask(pc)
        lines, code = pc.view()
        # From here on it answers nothing but errors.
        pc.qmp("human-monitor-command", {"command-line": "drive_del empty"})
        pc.allow(code)
        pc.says("The disk was not changed as planned", 60)
        disks.unchanged("after it was pulled out", disks.empty)
        print("ok: a disk that is pulled out does no harm", flush=True)

        # The disk that Toren runs from, of whose partitions two are of no use to it.
        pc.press("Begin again")
        pc.press("virtio-blk", "ListItem")
        pc.press("Start partition", "ListItem")
        pc.press("Delete")
        pc.press("Files, ", "ListItem")
        pc.press("Format")
        pc.press("Name: ")
        pc.write("die")
        pc.press("OK")
        pc.press("Next")
        ask(pc)
        allowed(pc, [WHICH, DELETE, FORMAT])
        pc.wait_serial(b"guard: ends in the middle", 30)
        pc.says("The disk was not changed as planned", 60)
        pc.says("the program that changes disks has ended")
        pc.close()
        pc.open(APP)
        pc.home()
        pc.guard(b"at the start", count=3)
        pc.says("virtio-blk, Partitions: 3")
        text = subprocess.run(["sgdisk", "-v", disks.own], capture_output=True, text=True).stdout
        if "No problems found" not in text:
            raise SystemExit(f"FAIL {text}")
        plan(pc)
        allowed(pc, [WHICH, DELETE, NEW])
        pc.says("The disk is changed", 60)
        print("ok: a program that dies in the middle of a change leaves no key behind", flush=True)

        pc.press("To the disks")
        pc.press(MODEL, "ListItem")
        pc.press("Empty the whole disk")
        pc.press("Free", "ListItem")
        pc.press("New partition")
        pc.press("Name: ")
        pc.write("all")
        pc.press("OK")
        pc.press("Next")
        ask(pc)
        allowed(pc, [WHICH, EMPTY, NEW])
        pc.says("The disk is changed", 60)
        pc.press("To the disks")
        pc.says("Partitions: 1 (all)")
        print("ok: an emptied disk gets a partition", flush=True)


def swap(iso, out, pictures):
    disks = Disks(out)
    # Without the partition, but with 2 GiB after Toren's.
    with open(disks.own, "r+b") as file:
        file.truncate(2 << 30)
    gpt_disk.sgdisk("-d", "4", "-e", str(disks.own))
    disks.outside = gpt_disk.outside_sha(disks.own, 3)
    with Window(iso, devices=disks.options()) as pc:
        pc.pictures = pictures
        pc.open_disks()
        pc.guard(b"at the start")
        pc.wait_serial(b"no swap partition", 30)
        pc.press(MODEL, "ListItem")
        pc.press("Free", "ListItem")
        pc.press("New partition")
        if any(n.name == "For Toren’s memory" for n in pc.says("For Linux")):
            raise SystemExit("FAIL a swap partition is offered on a disk that Toren does not run from")
        pc.press("virtio-blk", "ListItem")
        pc.press("Free", "ListItem")
        pc.press("New partition")
        pc.write("1")
        pc.press("For Toren’s memory")
        pc.keep("disks-6-swap")
        pc.press("OK")
        pc.press("Next")
        ask(pc)
        if b"can use the swap partition" in pc.text() or gpt_disk.outside_sha(disks.own, 3) != disks.outside:
            raise SystemExit("FAIL Toren had the swap partition before it was allowed")
        lines = allowed(pc, [WHICH, NEW])
        if lines[1] != f"{NEW} 1.0 GiB, Toren swap":
            raise SystemExit(f"FAIL the view shows {lines}")
        pc.says("The disk is changed", 60)
        pc.wait_serial(b"swap-service: programs can use the swap partition", 30)
        pc.guard(b"after a change")
        pc.press("To the disks")
        pc.press("virtio-blk", "ListItem")
        pc.says("Toren’s extra memory")
        pc.press("Free", "ListItem")
        pc.press("New partition")
        if any(n.name == "For Toren’s memory" for n in pc.says("For Linux")):
            raise SystemExit("FAIL a second swap partition is offered")
    first, last, kind = gpt_disk.partition(disks.own, 4)
    text = subprocess.run(["sgdisk", "-v", disks.own], capture_output=True, text=True).stdout
    if "No problems found" not in text or kind != gpt_disk.SWAP or last + 1 - first != 1 << 21:
        raise SystemExit(f"FAIL the swap partition is {first}..{last}, {kind}: {text}")
    if first != gpt_disk.partition(disks.own, 3)[1] + 1:
        raise SystemExit("FAIL the swap partition does not lie after Toren's")
    for disk, before in disks.before.items():
        if not beside.same(disk, before):
            raise SystemExit(f"FAIL {disk.name} changed")
    print("ok: an installed Toren gets a swap partition, and uses it at once", flush=True)


def desktop(iso, out, pictures):
    disks = Disks(out)
    with Window(iso, devices=disks.options()) as pc:
        pc.pictures = pictures
        pc.open_disks()
        plan(pc)
        mark = len(pc.transcript)
        pc.key("f12")
        pc.wait_serial(b"input failure (exit 2)", 30, mark)
        pc.wait_serial(b"gui-launcher: ready", 60, mark)
        disks.unchanged("when the desktop died")
        pc.open(APP)
        pc.home()
        plan(pc)
        allowed(pc, [WHICH, DELETE, NEW])
        pc.says("The disk is changed", 60)
    print("ok: the next desktop can change the disk", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso")
    parser.add_argument("parts", nargs="*", default=["changes", "repair", "trouble", "swap"])
    parser.add_argument("--pictures", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="check-disks-") as folder:
        def place(name):
            (Path(folder) / name).mkdir()
            return Path(folder) / name

        broken = None
        for part in args.parts:
            if part == "repair" and broken is None:
                parser.error("`repair` needs `changes` before it")
            if part == "changes":
                broken = changes(args.iso, place(part), args.pictures)
            elif part == "repair":
                repair(args.iso, place(part), args.pictures, broken)
            else:
                {"trouble": trouble, "swap": swap, "desktop": desktop}[part](args.iso, place(part), args.pictures)


if __name__ == "__main__":
    main()

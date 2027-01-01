#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""GPT test disks for the partition layer's QEMU cases (tests/run.sh).

The tables are written and checked with sgdisk (gdisk), an implementation independent of
Toren's own parser and writer (user/gpt.rs), so the two cross-check each other.

  gpt_disk.py build IMG [--corrupt-primary]
      64 MiB: 1 EFI system (16 MiB), 2 Microsoft basic data "Windows" (16 MiB), both full of
      fixed pseudo-random bytes, 3 Toren TFS (the rest, zero). Writes IMG.outside, the SHA-256
      of every byte outside partition 3 (both tables, the other partitions, the gaps).
      --corrupt-primary then breaks the primary header's CRC (the backup stays valid).
  gpt_disk.py outside IMG [N[,M]]
      Exit 0 if the bytes outside partition N (default 3), or outside N and M, are unchanged.
  gpt_disk.py extract IMG N OUT
      Copy partition N's bytes to the file OUT.
  gpt_disk.py verify IMG
      Exit 0 if sgdisk finds the table Toren wrote valid, with one Toren TFS partition.
  gpt_disk.py windows IMG
      2 GiB laid out like a Windows install that fills the disk: EFI system 100 MiB,
      Microsoft reserved 16 MiB, basic data with an NTFS boot sector and pseudo-random data
      at both ends, recovery 500 MiB at the end. For the installer's cases.
  gpt_disk.py windows-room IMG
      8 GiB laid out like a Windows install whose own partition was made smaller: EFI system
      partition 100 MiB (FAT32 with a file), reserved, basic data up to 1 GiB, 5 GiB free, recovery
      (number 5, so 4 is empty), and the end free. For installing beside other systems.
  gpt_disk.py to-old IMG
      Make an installed disk one from before the two system slots (ADR-0058, step 2): 1 EFI system
      partition of 256 MiB with the whole system of slot A, but another kernel, a file no version
      has, and in toren/boot.conf also `time = "off"`; 2 the Toren partition, byte for byte. The
      image gets 320 MiB smaller.
  gpt_disk.py cut IMG
      As a conversion of such a disk leaves it when the power goes while the table is written: the
      marker with Swedish settings in the first block (user/installer/src/settings.rs), nothing
      readable in the FAT after it, and the backup copy of the table damaged.
  gpt_disk.py slots IMG SELECTOR SYSTEM
      A disk as the installer leaves it, without running the installer: the selector (the sparse
      image that the installer carries) with the menu "a none", the system image in slot A, slot B
      and the Toren partition blank.
  gpt_disk.py choose IMG
      Let the selector's menu start its second entry by itself, as a person would choose it.
  gpt_disk.py tfs IMG
      Print one checksum of the Toren partition's bytes, its whole entry in both copies of the
      table, and the disk's GUID.
  gpt_disk.py tfs-newer IMG
      Give both labels of the installed disk's TFS a format version this code does not know.
  gpt_disk.py keep IMG N[,M]
      Write IMG.kept, the SHA-256 of every byte outside partition N, or outside N and M.
  gpt_disk.py kept IMG N[,M]
      Exit 0 if those bytes are unchanged.
  gpt_disk.py sealed IMG POOL
      A disk with one Toren TFS partition at 1 MiB exactly as large as the file POOL (an
      encrypted pool made by tfs-server's `write_unlock_test_pool`), POOL copied into it.
      For the unlock cases.
  gpt_disk.py swap IMG
      64 MiB for Toren TFS (1) and 3 GiB to swap to (2), which is more than Toren uses with 512 MiB of memory. All zero.
  gpt_disk.py swapped IMG
      Exit 0 if the swap partition has been written and shows nothing of what the programs of `test=swap` had in memory.
  gpt_disk.py find IMG TEXT
      Print the first sector of each block of 4 KiB that holds the text, for a fault there.
  gpt_disk.py middle IMG N
      Print a sector in the first part of partition N, for a fault there.
  gpt_disk.py stick IMG LOGS
      A USB stick laid out like the hardware test's (`make img-hwtest`): 1 EFI system
      "TOREN-TEST" (1 MiB, pseudo-random bytes), 2 basic data "TOREN-LOGS" holding the file
      system image LOGS. Writes IMG.outside like `build`, for partition 2.
  gpt_disk.py foreign IMG IMAGES
      128 MiB for the foreign file system case: 1 FAT32, 2 ext4, 3 NTFS, 4 exFAT (the
      user/foreign-fs test images from IMAGES, unpacked), 5 Toren TFS over the rest (zero).
      Writes IMG.outside like `build`, for partition 5, and IMG.outside-1-4-5 for partitions 1,
      4 and 5 (the FAT32 and exFAT partitions are written by the write checks).
  gpt_disk.py foreign-mbr IMG IMAGES [damaged]
      64 MiB with an MBR and no GPT: primary 1 FAT16 at LBA 63 (not 4 KiB aligned), extended 2
      from 17 MiB with logical 5 ext2 and logical 6 exFAT (at an odd sector again), each in its
      own EBR. No Toren partition: the disk must stay unchanged. `damaged`: the last EBR links
      back to itself, so the listing is right but must say that it may not be complete.
  gpt_disk.py installed IMG [converted]
      Exit 0 if sgdisk finds exactly the installer's table valid: from 1 MiB, one after the other,
      1 EFI system partition of 64 MiB, 3 and 4 the system slots of 256 MiB, and 2 Toren TFS over
      the rest, 1 MiB aligned. `converted`: 36, 110 and 110 MiB, as `update` makes of the old
      layout.
"""
import hashlib
import os
import random
import subprocess
import sys
import tempfile

SECTOR = 512
TOREN = "74FEEB0D-DC47-4976-8AAB-AE87B2058072"
SLOT = "02E84EFE-EA52-4D22-AFEC-5B3236523897"
SWAP = "D1C43838-BBC4-45D1-B0FF-448DD7AC9694"
MIB = 1 << 20


def sgdisk(*args):
    return subprocess.run(["sgdisk", *args], check=True, capture_output=True, text=True).stdout


def partition(img, n):
    info = sgdisk("-i", str(n), img)
    fields = dict(line.split(":", 1) for line in info.splitlines() if ":" in line)
    first = int(fields["First sector"].split()[0])
    last = int(fields["Last sector"].split()[0])
    guid = fields["Partition GUID code"].split()[0]
    return first, last, guid


def outside_sha(img, n=3):
    """The SHA-256 of every byte outside partition `n` (an int, or a list of ints)."""
    skip = sorted(partition(img, i)[:2] for i in (n if isinstance(n, list) else [n]))
    h = hashlib.sha256()
    with open(img, "rb") as f:
        at = 0
        for first, last in skip:
            f.seek(at * SECTOR)
            h.update(f.read((first - at) * SECTOR))
            at = last + 1
        f.seek(at * SECTOR)
        h.update(f.read())
    return h.hexdigest()


def outside_file(img, ns):
    return img + ".outside" + ("" if len(ns) == 1 else "-" + "-".join(map(str, sorted(ns))))


def build(img, corrupt, swaps=False):
    with open(img, "wb") as f:
        f.truncate(64 << 20)
    sgdisk(
        "-o",
        "-n", "1:2048:+16M", "-t", "1:EF00", "-c", "1:EFI",
        "-n", "2:0:+16M", "-t", "2:0700", "-c", "2:Windows",
        "-n", "3:0:+22M" if swaps else "3:0:0", "-t", f"3:{TOREN}", "-c", "3:Toren",
        *(["-n", "4:0:0", "-t", f"4:{SWAP}", "-c", "4:Toren swap"] if swaps else []),
        img,
    )
    rng = random.Random(2026_12_16)
    with open(img, "r+b") as f:
        for n in (1, 2):
            first, last, _ = partition(img, n)
            f.seek(first * SECTOR)
            f.write(rng.randbytes((last + 1 - first) * SECTOR))
    with open(img + ".outside", "w") as f:
        f.write(outside_sha(img))
    if corrupt:
        with open(img, "r+b") as f:
            f.seek(SECTOR + 40)  # first usable LBA: the header CRC no longer matches
            b = f.read(1)
            f.seek(SECTOR + 40)
            f.write(bytes([b[0] ^ 0xFF]))


def swap(img):
    with open(img, "wb") as f:
        f.truncate(3138 * MIB)
    sgdisk(
        "-o",
        "-n", "1:2048:+64M", "-t", f"1:{TOREN}", "-c", "1:Toren TFS",
        "-n", "2:0:+3072M", "-t", f"2:{SWAP}", "-c", "2:Toren swap",
        img,
    )


def swapped(img):
    first, last, _ = partition(img, 2)
    written = 0
    with open(img, "rb") as f:
        f.seek(first * SECTOR)
        for _ in range((last + 1 - first) * SECTOR // MIB):
            data = f.read(MIB)
            written += data.count(0) < MIB // 2
            # Each page of those programs begins with it. So does any other page that is not encrypted have runs of zeroes.
            if b"NotSeen!" in data:
                print("a page of a program is on the disk as it is")
                return False
    print(f"{written} MiB of the swap partition have been used")
    return written > 0


def find(img, text):
    with open(img, "rb") as f:
        data = f.read()
    blocks, at = [], data.find(text)
    while at >= 0:
        blocks.append(at // 4096 * 4096 // SECTOR)
        at = data.find(text, at // 4096 * 4096 + 4096)
    if not blocks:
        raise SystemExit(f"{text!r} is not on the disk")
    return blocks


def unpack(images, name):
    import gzip
    with gzip.open(f"{images}/{name}.img.gz", "rb") as f:
        return f.read()


def foreign(img, images):
    with open(img, "wb") as f:
        f.truncate(128 << 20)
    sgdisk(
        "-o",
        "-n", "1:2048:+40M", "-t", "1:0700", "-c", "1:FAT32",
        "-n", "2:0:+8M", "-t", "2:8300", "-c", "2:ext4",
        "-n", "3:0:+16M", "-t", "3:0700", "-c", "3:NTFS",
        "-n", "4:0:+8M", "-t", "4:0700", "-c", "4:exFAT",
        "-n", "5:0:0", "-t", f"5:{TOREN}", "-c", "5:Toren",
        img,
    )
    with open(img, "r+b") as f:
        for n, name in ((1, "fat32"), (2, "ext4"), (3, "ntfs"), (4, "exfat")):
            first, last, _ = partition(img, n)
            data = unpack(images, name)
            if len(data) != (last + 1 - first) * SECTOR:
                raise SystemExit(f"{name}: {len(data)} bytes, partition {first}..{last}")
            f.seek(first * SECTOR)
            f.write(data)
    with open(img + ".outside", "w") as f:
        f.write(outside_sha(img, 5))
    # FAT and exFAT writing change partitions 1 and 4 too.
    with open(outside_file(img, [1, 4, 5]), "w") as f:
        f.write(outside_sha(img, [1, 4, 5]))


def mbr_entry(sector, i, kind, first, count):
    at = 446 + 16 * i
    sector[at + 4] = kind
    sector[at + 8:at + 12] = first.to_bytes(4, "little")
    sector[at + 12:at + 16] = count.to_bytes(4, "little")
    sector[510:512] = b"\x55\xaa"


def foreign_mbr(img, images, damaged=False):
    total = (64 << 20) // SECTOR
    ext, ebr2 = 34816, 34816 + 12288
    fat16, ext2, exfat = (unpack(images, n) for n in ("fat16", "ext2", "exfat"))
    mbr, ebr1, ebr2s = bytearray(SECTOR), bytearray(SECTOR), bytearray(SECTOR)
    mbr_entry(mbr, 0, 0x06, 63, len(fat16) // SECTOR)
    mbr_entry(mbr, 1, 0x0F, ext, total - ext)
    # EBR 1: logical 5 at +2048 from it; the next EBR, relative to the extended partition.
    mbr_entry(ebr1, 0, 0x83, 2048, len(ext2) // SECTOR)
    mbr_entry(ebr1, 1, 0x05, ebr2 - ext, 63 + len(exfat) // SECTOR)
    # EBR 2: logical 6 at +63 from it, the last.
    mbr_entry(ebr2s, 0, 0x07, 63, len(exfat) // SECTOR)
    if damaged:
        mbr_entry(ebr2s, 1, 0x05, ebr2 - ext, 1)
    assert 63 + len(fat16) // SECTOR <= ext and ext + 2048 + len(ext2) // SECTOR <= ebr2
    with open(img, "wb") as f:
        f.truncate(total * SECTOR)
        for lba, data in ((0, mbr), (63, fat16), (ext, ebr1), (ext + 2048, ext2),
                          (ebr2, ebr2s), (ebr2 + 63, exfat)):
            f.seek(lba * SECTOR)
            f.write(data)


def windows(img):
    with open(img, "wb") as f:
        f.truncate(2 << 30)
    sgdisk(
        "-o",
        "-n", "1:2048:+100M", "-t", "1:EF00", "-c", "1:EFI system partition",
        "-n", "2:0:+16M", "-t", "2:0C01", "-c", "2:Microsoft reserved partition",
        "-n", "3:0:-500M", "-t", "3:0700", "-c", "3:Basic data partition",
        "-n", "4:0:0", "-t", "4:2700", "-c", "4:Recovery",
        img,
    )
    rng = random.Random(2026_12_16_2)
    with open(img, "r+b") as f:
        first, last, _ = partition(img, 3)
        boot = bytearray(rng.randbytes(SECTOR))
        boot[3:11] = b"NTFS    "
        boot[510:512] = b"\x55\xaa"
        f.seek(first * SECTOR)
        f.write(boot + rng.randbytes((8 << 20) - SECTOR))
        f.seek((last + 1) * SECTOR - (8 << 20))
        f.write(rng.randbytes(8 << 20))
        for n in (1, 4):
            first, _, _ = partition(img, n)
            f.seek(first * SECTOR)
            # Where the installer puts its system: every block it leaves out shows (DOS-268).
            f.write(rng.randbytes(100 << 20 if n == 1 else 1 << 20))


def windows_room(img):
    with open(img, "wb") as f:
        f.truncate(8 << 30)
    gib = (1 << 30) // SECTOR
    sgdisk(
        "-o",
        "-n", "1:2048:+100M", "-t", "1:EF00", "-c", "1:EFI system partition",
        "-n", "2:0:+16M", "-t", "2:0C01", "-c", "2:Microsoft reserved partition",
        "-n", f"3:0:{gib - 1}", "-t", "3:0700", "-c", "3:Basic data partition",
        "-n", f"5:{6 * gib}:+500M", "-t", "5:2700", "-c", "5:Recovery",
        img,
    )
    rng = random.Random(2026_12_30)
    with open(img, "r+b") as f:
        for n in (3, 5):
            first, last, _ = partition(img, n)
            for at in (first * SECTOR, (last + 1) * SECTOR - (4 << 20)):
                f.seek(at)
                f.write(rng.randbytes(4 << 20))
        # The free space holds what was there before.
        for at in (1 << 30, (1 << 30) + (577 << 20), (4 << 30) - (4 << 20)):
            f.seek(at)
            f.write(rng.randbytes(4 << 20))
    with tempfile.TemporaryDirectory() as tmp:
        with open(f"{tmp}/file", "w") as f:
            f.write("another system starts here\n")
        esp = f"{img}@@{2048 * SECTOR}"
        for command in (["mformat", "-i", esp, "-F", "-T", str((100 << 20) // SECTOR), "-h", "16", "-s", "63", "::"],
                        ["mcopy", "-i", esp, f"{tmp}/file", "::/file.txt"]):
            subprocess.run(command, check=True, env={**os.environ, "MTOOLS_SKIP_CHECK": "1"})


def installed(img, converted):
    check = subprocess.run(["sgdisk", "-v", img], capture_output=True, text=True).stdout
    listing = sgdisk("-p", img)
    count = sum(1 for line in listing.splitlines() if line.strip()[:1].isdigit())
    ok = "No problems found" in check and count == (4 if converted else 5)
    esp, slot = (36, 110) if converted else (64, 256)
    at = MIB // SECTOR
    for n, kind, size in ((1, "C12A7328-F81F-11D2-BA4B-00A0C93EC93B", esp), (3, SLOT, slot), (4, SLOT, slot)):
        first, last, guid = partition(img, n)
        ok &= guid.upper() == kind and first == at and (last + 1 - first) * SECTOR == size * MIB
        at = last + 1
    first, last, toren = partition(img, 2)
    ok &= toren.upper() == TOREN and first == at and (last + 1) * SECTOR % MIB == 0
    if ok and not converted:
        # Swapping gets an eighth of a small disk (ADR-0039).
        at = last + 1
        first, last, swap = partition(img, 5)
        ok = swap.upper() == SWAP and first == at and (last + 1 - first) * SECTOR == (os.path.getsize(img) // MIB - 2) // 8 * MIB
    # Nothing but the backup table is left after it.
    ok &= os.path.getsize(img) - (last + 1) * SECTOR <= MIB + 33 * SECTOR
    if not ok:
        print(check, listing)
    return ok


def sealed(img, pool):
    with open(pool, "rb") as f:
        data = f.read()
    with open(img, "wb") as f:
        f.truncate((2 << 20) + len(data))
    end = 2048 + len(data) // SECTOR - 1
    sgdisk("-o", "-n", f"1:2048:{end}", "-t", f"1:{TOREN}", "-c", "1:Toren", img)
    first, last, _ = partition(img, 1)
    if (last + 1 - first) * SECTOR != len(data):
        raise SystemExit(f"partition {first}..{last} does not fit the pool ({len(data)} bytes)")
    with open(img, "r+b") as f:
        f.seek(first * SECTOR)
        f.write(data)


def stick(img, logs):
    with open(logs, "rb") as f:
        data = f.read()
    with open(img, "wb") as f:
        f.truncate((4 << 20) + len(data))
    end = 4096 + len(data) // SECTOR - 1
    sgdisk(
        "-o",
        "-n", "1:2048:+1M", "-t", "1:EF00", "-c", "1:TOREN-TEST",
        "-n", f"2:4096:{end}", "-t", "2:0700", "-c", "2:TOREN-LOGS",
        img,
    )
    with open(img, "r+b") as f:
        first, last, _ = partition(img, 1)
        f.seek(first * SECTOR)
        f.write(random.Random(2026_12_22).randbytes((last + 1 - first) * SECTOR))
        f.seek(4096 * SECTOR)
        f.write(data)
    with open(outside_file(img, [2]), "w") as f:
        f.write(outside_sha(img, 2))


def copy_bytes(src, at, dst, to, size):
    """`size` bytes from `at` in the open file `src` to `to` in `dst`; zero pieces stay holes."""
    src.seek(at)
    while size:
        data = src.read(min(size, MIB))
        if any(data):
            dst.seek(to)
            dst.write(data)
        to += len(data)
        size -= len(data)


def to_old(img):
    first, last, _ = partition(img, 2)
    size = (last + 1 - first) * SECTOR
    slot = partition(img, 3)[0] * SECTOR
    old, esp_bytes = f"{img}.old", 256 * MIB
    # Nor did it have a partition for swapping, which is the last one.
    swap_first, swap_last, _ = partition(img, 5)
    moved = first * SECTOR - (MIB + esp_bytes) + (swap_last + 1 - swap_first) * SECTOR
    with open(old, "wb") as f:
        f.truncate(os.path.getsize(img) - moved)
    start = (MIB + esp_bytes) // SECTOR
    sgdisk(
        "-o",
        "-n", f"1:2048:{start - 1}", "-t", "1:EF00", "-c", "1:EFI system partition",
        "-n", f"2:{start}:{start + size // SECTOR - 1}", "-t", f"2:{TOREN}", "-c", "2:Toren TFS",
        old,
    )
    env = {**os.environ, "MTOOLS_SKIP_CHECK": "1"}

    def run(*args, **more):
        return subprocess.run(args, check=True, env=env, **more)

    with tempfile.TemporaryDirectory() as tmp:
        def put(data, path):
            with open(f"{tmp}/file", "wb") as f:
                f.write(data)
            run("mcopy", "-o", "-i", esp, f"{tmp}/file", path)

        # Laid out as `make esp-image` did it before the slots.
        esp = f"{tmp}/esp.img"
        run("mformat", "-C", "-i", esp, "-T", str(esp_bytes // SECTOR), "-h", "64", "-s", "32", "-F",
            "-v", "TOREN-ESP", "::")
        os.mkdir(f"{tmp}/files")
        run("mcopy", "-s", "-i", f"{img}@@{slot}", "::/EFI", "::/boot", f"{tmp}/files")
        run("mcopy", "-s", "-i", esp, f"{tmp}/files/EFI", f"{tmp}/files/boot", "::/")
        run("mmd", "-i", esp, "::/toren")
        conf = run("mtype", "-i", f"{img}@@{MIB}", "::/toren/boot.conf", capture_output=True).stdout
        put(conf.rstrip(b"\n") + b'\ntime = "off"\n', "::/toren/boot.conf")
        put(b"an older kernel", "::/boot/kernel")
        put(b"only in the older version", "::/boot/old.txt")
        with open(old, "r+b") as f:
            with open(esp, "rb") as src:
                copy_bytes(src, 0, f, MIB, esp_bytes)
            with open(img, "rb") as src:
                copy_bytes(src, first * SECTOR, f, start * SECTOR, size)
    os.replace(old, img)


def cut(img):
    first, _, _ = partition(img, 1)
    marker = b'TOREN-UPDATE-1\nlang = "sv"\nkeymap = "se"\nend\n'
    with open(img, "r+b") as f:
        f.seek(first * SECTOR)
        f.write(marker.ljust(4096, b"\0"))
        f.write(random.Random(2026_12_23).randbytes(1 << 20))
        # The backup header is the last sector; the table is written there first.
        f.seek(-SECTOR, os.SEEK_END)
        f.write(bytes(SECTOR))


def menu_at(img):
    """Where the start menu of the installed disk is, in bytes."""
    first, _, _ = partition(img, 1)
    with open(img, "rb") as f:
        f.seek(first * SECTOR + 16 * SECTOR)
        locator = f.read(SECTOR)
    if locator[:16] != b"TOREN-SELECTOR-1":
        raise SystemExit("no locator in the selector")
    return (first + int.from_bytes(locator[16:20], "little")) * SECTOR


def slots(img, selector, system):
    with open(img, "wb") as f:
        f.truncate(1792 * MIB)
    sgdisk(
        "-o",
        "-n", "1:2048:+64M", "-t", "1:EF00", "-c", "1:EFI system partition",
        "-n", "3:0:+256M", "-t", f"3:{SLOT}", "-c", "3:Toren system A",
        "-n", "4:0:+256M", "-t", f"4:{SLOT}", "-c", "4:Toren system B",
        "-n", f"2:0:{1791 * MIB // SECTOR - 1}", "-t", f"2:{TOREN}", "-c", "2:Toren TFS",
        img,
    )
    with open(img, "r+b") as f:
        with open(system, "rb") as src:
            copy_bytes(src, 0, f, partition(img, 3)[0] * SECTOR, os.path.getsize(system))
        # tools/esp_sparse.py: the magic, how many extents, then each one's first block and length.
        with open(selector, "rb") as src:
            count = int.from_bytes(src.read(32)[28:], "little")
            extents = [[int.from_bytes(src.read(4), "little") for _ in range(2)] for _ in range(count)]
            for first, blocks in extents:
                f.seek(partition(img, 1)[0] * SECTOR + first * 4096)
                f.write(src.read(blocks * 4096))
        f.flush()
        f.seek(menu_at(img))
        menu = (b"# TOREN-SLOTS-1 a none\ntimeout: 0\n\n/Toren OS\n    protocol: efi\n"
                b"    path: boot(3):/EFI/BOOT/BOOTX64.EFI\n")
        f.write(menu.ljust(SECTOR, b"\n"))


def choose(img):
    at = menu_at(img)
    with open(img, "r+b") as f:
        f.seek(at)
        menu = f.read(SECTOR).rstrip(b"\n") + b"\n"
        menu = menu.replace(b"\ntimeout:", b"\ndefault_entry: 2\ntimeout:", 1)
        f.seek(at)
        f.write(menu.ljust(SECTOR, b"\n"))


def tfs_sum(img):
    first, last, _ = partition(img, 2)
    h = hashlib.sha256()
    with open(img, "rb") as f:
        size = os.path.getsize(img)
        for header in (SECTOR, size - SECTOR):
            f.seek(header + 56)
            h.update(f.read(16))
            f.seek(header + 72)
            f.seek(int.from_bytes(f.read(8), "little") * SECTOR + 128)
            h.update(f.read(128))
        f.seek(first * SECTOR)
        left = (last + 1 - first) * SECTOR
        while left:
            data = f.read(min(left, MIB))
            h.update(data)
            left -= len(data)
    return h.hexdigest()


def tfs_newer(img):
    first, last, _ = partition(img, 2)
    with open(img, "r+b") as f:
        # The label blocks: the first and the last block. Minor version at 10, SHA-384 at the end
        # (docs/TFS_FORMAT.md).
        for at in (first * SECTOR, (last + 1) * SECTOR - 4096):
            f.seek(at)
            block = bytearray(f.read(4096))
            block[10] += 1
            block[-48:] = hashlib.sha384(block[:-48]).digest()
            f.seek(at)
            f.write(block)


def main():
    cmd, img = sys.argv[1], sys.argv[2]
    if cmd == "swap":
        swap(img)
        return 0
    if cmd == "swapped":
        return 0 if swapped(img) else 1
    if cmd == "find":
        print(*find(img, sys.argv[3].encode()))
        return 0
    if cmd == "middle":
        print(partition(img, int(sys.argv[3]))[0] + 40 * MIB // SECTOR)
        return 0
    if cmd == "build":
        build(img, "--corrupt-primary" in sys.argv[3:])
        return 0
    if cmd == "outside":
        ns = [int(x) for x in sys.argv[3].split(",")] if len(sys.argv) > 3 else [3]
        with open(outside_file(img, ns)) as f:
            return 0 if f.read().strip() == outside_sha(img, ns if len(ns) > 1 else ns[0]) else 1
    if cmd == "extract":
        first, last, _ = partition(img, int(sys.argv[3]))
        with open(img, "rb") as f, open(sys.argv[4], "wb") as out:
            f.seek(first * SECTOR)
            out.write(f.read((last + 1 - first) * SECTOR))
        return 0
    if cmd == "foreign":
        foreign(img, sys.argv[3])
        return 0
    if cmd == "foreign-mbr":
        foreign_mbr(img, sys.argv[3], "damaged" in sys.argv[4:])
        return 0
    if cmd == "stick":
        stick(img, sys.argv[3])
        return 0
    if cmd in ("to-old", "cut", "choose"):
        {"to-old": to_old, "cut": cut, "choose": choose}[cmd](img)
        return 0
    if cmd == "slots":
        slots(img, sys.argv[3], sys.argv[4])
        return 0
    if cmd == "tfs":
        print(tfs_sum(img))
        return 0
    if cmd == "tfs-newer":
        tfs_newer(img)
        return 0
    if cmd in ("keep", "kept"):
        now = outside_sha(img, [int(x) for x in sys.argv[3].split(",")])
        if cmd == "keep":
            with open(f"{img}.kept", "w") as f:
                f.write(now)
            return 0
        with open(f"{img}.kept") as f:
            return 0 if f.read().strip() == now else 1
    if cmd == "sealed":
        sealed(img, sys.argv[3])
        return 0
    if cmd == "windows":
        windows(img)
        return 0
    if cmd == "windows-room":
        windows_room(img)
        return 0
    if cmd == "installed":
        return 0 if installed(img, "converted" in sys.argv[3:]) else 1
    if cmd == "verify":
        check = subprocess.run(["sgdisk", "-v", img], capture_output=True, text=True).stdout
        first, last, guid = partition(img, 1)
        ok = "No problems found" in check and guid.upper() == TOREN
        ok &= first * SECTOR % (1 << 20) == 0 and (last + 1) * SECTOR % (1 << 20) == 0
        if not ok:
            print(check, first, last, guid)
        return 0 if ok else 1
    return 2


if __name__ == "__main__":
    sys.exit(main())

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
  gpt_disk.py esp-old IMG
      Make the EFI system partition of an installed disk an older one: another kernel, a file no
      version has, and in toren/boot.conf also `time = "off"`. Leaves the rest alone.
  gpt_disk.py esp-cut IMG
      As an update that was cut off leaves it: the marker with Swedish settings in the first
      block (user/installer/src/settings.rs), and nothing readable in the FAT after it.
  gpt_disk.py tfs-newer IMG
      Give both labels of the installed disk's TFS a format version this code does not know.
  gpt_disk.py keep IMG
      Write IMG.kept, the SHA-256 of every byte outside the EFI system partition.
  gpt_disk.py kept IMG
      Exit 0 if those bytes are unchanged.
  gpt_disk.py sealed IMG POOL
      A disk with one Toren TFS partition at 1 MiB exactly as large as the file POOL (an
      encrypted pool made by tfs-server's `write_unlock_test_pool`), POOL copied into it.
      For the unlock cases.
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
  gpt_disk.py installed IMG
      Exit 0 if sgdisk finds exactly the installer's table valid: 1 EFI system partition of
      256 MiB at 1 MiB, 2 Toren TFS over the rest, both 1 MiB aligned.
"""
import hashlib
import os
import random
import subprocess
import sys
import tempfile

SECTOR = 512
TOREN = "74FEEB0D-DC47-4976-8AAB-AE87B2058072"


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


def build(img, corrupt):
    with open(img, "wb") as f:
        f.truncate(64 << 20)
    sgdisk(
        "-o",
        "-n", "1:2048:+16M", "-t", "1:EF00", "-c", "1:EFI",
        "-n", "2:0:+16M", "-t", "2:0700", "-c", "2:Windows",
        "-n", "3:0:0", "-t", f"3:{TOREN}", "-c", "3:Toren",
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
            f.write(rng.randbytes(64 << 20 if n == 1 else 1 << 20))


def installed(img):
    check = subprocess.run(["sgdisk", "-v", img], capture_output=True, text=True).stdout
    listing = sgdisk("-p", img)
    esp_first, esp_last, esp = partition(img, 1)
    first, last, toren = partition(img, 2)
    count = sum(1 for line in listing.splitlines() if line.strip()[:1].isdigit())
    ok = "No problems found" in check and count == 2
    ok &= esp.upper() == "C12A7328-F81F-11D2-BA4B-00A0C93EC93B" and toren.upper() == TOREN
    ok &= esp_first == 2048 and (esp_last + 1 - esp_first) * SECTOR == 256 << 20
    ok &= first == esp_last + 1 and (last + 1) * SECTOR % (1 << 20) == 0
    if not ok:
        print(check, listing, esp_first, esp_last, first, last)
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


def esp_old(img):
    first, _, _ = partition(img, 1)
    esp = f"{img}@@{first * SECTOR}"
    env = {**os.environ, "MTOOLS_SKIP_CHECK": "1"}
    with tempfile.TemporaryDirectory() as tmp:
        def put(name, data, path):
            with open(os.path.join(tmp, name), "wb") as f:
                f.write(data)
            subprocess.run(["mcopy", "-o", "-i", esp, os.path.join(tmp, name), path], check=True, env=env)

        conf = subprocess.run(["mtype", "-i", esp, "::/toren/boot.conf"], check=True, capture_output=True, env=env)
        put("boot.conf", conf.stdout.rstrip(b"\n") + b'\ntime = "off"\n', "::/toren/boot.conf")
        put("kernel", b"an older kernel", "::/boot/kernel")
        put("old.txt", b"only in the older version", "::/boot/old.txt")


def esp_cut(img):
    first, _, _ = partition(img, 1)
    marker = b'TOREN-UPDATE-1\nlang = "sv"\nkeymap = "se"\nend\n'
    with open(img, "r+b") as f:
        f.seek(first * SECTOR)
        f.write(marker.ljust(4096, b"\0"))
        f.write(random.Random(2026_12_23).randbytes(1 << 20))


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
    if cmd == "esp-old":
        esp_old(img)
        return 0
    if cmd == "esp-cut":
        esp_cut(img)
        return 0
    if cmd == "tfs-newer":
        tfs_newer(img)
        return 0
    if cmd == "keep":
        with open(f"{img}.kept", "w") as f:
            f.write(outside_sha(img, 1))
        return 0
    if cmd == "kept":
        with open(f"{img}.kept") as f:
            return 0 if f.read().strip() == outside_sha(img, 1) else 1
    if cmd == "sealed":
        sealed(img, sys.argv[3])
        return 0
    if cmd == "windows":
        windows(img)
        return 0
    if cmd == "installed":
        return 0 if installed(img) else 1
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

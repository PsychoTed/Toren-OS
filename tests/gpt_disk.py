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
  gpt_disk.py outside IMG
      Exit 0 if the bytes outside partition 3 are unchanged.
  gpt_disk.py verify IMG
      Exit 0 if sgdisk finds the table Toren wrote valid, with one Toren TFS partition.
"""
import hashlib
import random
import subprocess
import sys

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


def outside_sha(img):
    first, last, _ = partition(img, 3)
    h = hashlib.sha256()
    with open(img, "rb") as f:
        h.update(f.read(first * SECTOR))
        f.seek((last + 1) * SECTOR)
        h.update(f.read())
    return h.hexdigest()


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


def main():
    cmd, img = sys.argv[1], sys.argv[2]
    if cmd == "build":
        build(img, "--corrupt-primary" in sys.argv[3:])
        return 0
    if cmd == "outside":
        with open(img + ".outside") as f:
            return 0 if f.read().strip() == outside_sha(img) else 1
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

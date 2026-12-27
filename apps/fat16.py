# SPDX-License-Identifier: MIT OR Apache-2.0
"""Small disks with files, as from a camera, for the QEMU checks of the apps."""
import struct
import uuid
import zlib

SECTOR = 512
START = 63


def fat16(files):
    """A disk with an MBR and one FAT16 partition with `files` (8.3 name: bytes) in its root."""
    volume = fat16_volume(files)
    entry = struct.pack("<B3sB3sII", 0, b"\0" * 3, 6, b"\0" * 3, START, len(volume) // SECTOR)
    mbr = (b"\0" * 446 + entry).ljust(510, b"\0") + b"\x55\xaa"
    return mbr.ljust(START * SECTOR, b"\0") + volume


def beside_toren(files):
    """A 64 MiB disk with a GPT: 1 such a FAT16 partition, 2 a blank one for Toren's files."""
    sectors, first, toren = (64 << 20) // SECTOR, 2048, 16384
    volume = fat16_volume(files)
    entries = b""
    for number, (kind, start, end) in enumerate((
            ("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", first, first + len(volume) // SECTOR - 1),
            ("74FEEB0D-DC47-4976-8AAB-AE87B2058072", toren, sectors - 2049)), 1):
        entries += struct.pack("<16s16sQQQ72s", uuid.UUID(kind).bytes_le, uuid.UUID(int=number).bytes_le,
                               start, end, 0, b"")
    entries = entries.ljust(128 * 128, b"\0")

    def header(here, other, table):
        def fields(checksum):
            return struct.pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 0x10000, 92, checksum, 0, here, other, 34,
                               sectors - 34, uuid.UUID(int=99).bytes_le, table, 128, 128, zlib.crc32(entries))
        return fields(zlib.crc32(fields(0))).ljust(SECTOR, b"\0")

    disk = bytearray(sectors * SECTOR)
    whole = struct.pack("<B3sB3sII", 0, b"\0\2\0", 0xEE, b"\xff" * 3, 1, sectors - 1)
    disk[446:512] = whole.ljust(64, b"\0") + b"\x55\xaa"
    disk[SECTOR:34 * SECTOR] = header(1, sectors - 1, 2) + entries
    disk[-33 * SECTOR:] = entries + header(sectors - 1, 1, sectors - 33)
    disk[first * SECTOR:first * SECTOR + len(volume)] = volume
    return bytes(disk)


def fat16_volume(files):
    # Not fewer than makes it FAT16, and room for more files than there are.
    clusters, roots = max(5000, sum(len(data) // SECTOR + 2 for data in files.values())), 32
    per_fat = (clusters + 2) * 2 // SECTOR + 1
    assert clusters < 14000, "no room before Toren's partition"
    boot = bytearray(SECTOR)
    boot[:62] = struct.pack(
        "<3s8sHBHBHHBHHHIIBBBI11s8s", b"\xeb\x3c\x90", b"TOREN   ", SECTOR, 1, 1, 2, roots, 0, 0xF8,
        per_fat, 63, 255, START, 1 + 2 * per_fat + roots * 32 // SECTOR + clusters, 0x80, 0, 0x29, 1,
        b"PHOTOS     ", b"FAT16   ")
    boot[510:] = b"\x55\xaa"
    fat, root, data, cluster = [0xFFF8, 0xFFFF], b"", b"", 2
    for name, content in files.items():
        stem, extension = name.split(".")
        count = -(-len(content) // SECTOR)
        root += struct.pack("<8s3sB10xHHHI", stem.ljust(8).encode(), extension.encode(), 0x20,
                            0, 0x5D98, cluster, len(content))
        fat += list(range(cluster + 1, cluster + count)) + [0xFFFF]
        data += content.ljust(count * SECTOR, b"\0")
        cluster += count
    table = struct.pack(f"<{len(fat)}H", *fat).ljust(per_fat * SECTOR, b"\0")
    return bytes(boot) + table * 2 + root.ljust(roots * 32, b"\0") + data.ljust(clusters * SECTOR, b"\0")

#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Pack a FAT32 image (`make esp-image`) into the installer's sparse format
(user/installer/src/image.rs): the zero blocks are left out, and the installer
writes zeros for them up to the end of the last cluster in use. Only the free
clusters after that keep what the disk held before (DOS-268).

With `--selector` the image is the EFI system partition of an installed disk
(ADR-0058): a locator is first written into its reserved sector 16, saying in
which sectors the start menu and `toren/boot.conf` lie (user/boot-slots.rs), so
both can be replaced in place without a FAT writer. Without it the image is a
system slot, and the locator says where its start menu lies, for the same
reason: the menu names the selector's partition (START), whose number differs
on a disk that Toren shares.

Usage: esp_sparse.py [--selector] <image> <output>
"""
import struct
import sys

BLOCK = 4096
SECTOR = 512
MAGIC = b"TOREN-ESP-SPARS3"
LOCATOR = b"TOREN-SELECTOR-1"
LOCATOR_AT = 16 * SECTOR
MENU = ("BOOT", "LIMINE", "LIMINE.CONF")
BOOT_CONF = ("TOREN", "BOOT.CONF")
SLOT_LOCATOR = b"TOREN-SYSTEM-001"
START = b"module_path: boot(001):/toren/boot.conf"


def find_file(data, path):
    """The byte offsets of the clusters of a file in a FAT32 image, their size,
    and the file's, by long or short names, case-insensitive."""
    bps = struct.unpack_from("<H", data, 11)[0]
    spc = data[13]
    reserved = struct.unpack_from("<H", data, 14)[0]
    fats = data[16]
    fat_size = struct.unpack_from("<I", data, 36)[0]
    cluster = struct.unpack_from("<I", data, 44)[0]
    data_start = (reserved + fats * fat_size) * bps
    cluster_bytes = spc * bps

    def chain(first):
        c = first
        while 2 <= c < 0x0FFFFFF8:
            yield data_start + (c - 2) * cluster_bytes
            c = struct.unpack_from("<I", data, reserved * bps + 4 * c)[0] & 0x0FFFFFFF

    for depth, name in enumerate(path):
        found = None
        lfn = {}
        for base in chain(cluster):
            for at in range(base, base + cluster_bytes, 32):
                entry = data[at:at + 32]
                if entry[0] == 0:
                    break
                if entry[0] == 0xE5:
                    lfn = {}
                    continue
                if entry[11] == 0x0F:
                    part = (entry[1:11] + entry[14:26] + entry[28:32]).decode("utf-16-le", "replace")
                    lfn[entry[0] & 0x1F] = part.split("\0")[0]
                    continue
                short = entry[:8].decode("latin-1").rstrip() + (
                    "." + entry[8:11].decode("latin-1").rstrip() if entry[8:11].strip() else "")
                long = "".join(lfn[k] for k in sorted(lfn)) if lfn else short
                lfn = {}
                if name.upper() in (short.upper(), long.upper()):
                    first = struct.unpack_from("<H", entry, 20)[0] << 16 | struct.unpack_from("<H", entry, 26)[0]
                    found = (first, struct.unpack_from("<I", entry, 28)[0], entry[11] & 0x10)
            if found:
                break
        if not found:
            sys.exit(f"esp_sparse: {'/'.join(path)} not in the image")
        cluster, size, is_dir = found
        if depth == len(path) - 1:
            if is_dir or size == 0:
                sys.exit(f"esp_sparse: {'/'.join(path)} must be a file with something in it")
            return list(chain(cluster)), cluster_bytes, size
        if not is_dir:
            sys.exit(f"esp_sparse: {name} is not a directory")


def add_locator(data):
    """The image with the places of the two files in its locator sector."""
    places = []
    for path in (MENU, BOOT_CONF):
        (at, *_), _, size = find_file(data, path)
        if size != SECTOR or at % SECTOR:
            sys.exit(f"esp_sparse: {'/'.join(path)} must be exactly one sector")
        places.append(at // SECTOR)
    return put_locator(data, LOCATOR, places)


def add_slot_locator(data):
    """The image with the place of its menu in its locator sector: `u32` sector
    and `u32` bytes, or zeros when the menu does not name the selector (with
    Secure Boot)."""
    clusters, cluster_bytes, size = find_file(data, MENU)
    menu = b"".join(data[at:at + cluster_bytes] for at in clusters)[:size]
    if START not in menu:
        return put_locator(data, SLOT_LOCATOR, (0, 0))
    first = clusters[0]
    if clusters != [first + i * cluster_bytes for i in range(len(clusters))]:
        sys.exit("esp_sparse: the system's start menu is not in one piece")
    return put_locator(data, SLOT_LOCATOR, (first // SECTOR, size))


def put_locator(data, magic, places):
    reserved = struct.unpack_from("<H", data, 14)[0] * struct.unpack_from("<H", data, 11)[0]
    if reserved < LOCATOR_AT + SECTOR or any(data[LOCATOR_AT:LOCATOR_AT + SECTOR]):
        sys.exit("esp_sparse: no free reserved sector for the locator")
    sector = (magic + struct.pack("<II", *places)).ljust(SECTOR, b"\0")
    return data[:LOCATOR_AT] + sector + data[LOCATOR_AT + SECTOR:]


def main(src, dst, selector=False):
    data = open(src, "rb").read()
    if len(data) % BLOCK:
        sys.exit("esp_sparse: image size is not a multiple of 4 KiB")
    boot = data[:512]
    if boot[510:512] != b"\x55\xaa" or boot[82:90] != b"FAT32   ":
        sys.exit("esp_sparse: not a FAT32 image")
    data = add_locator(data) if selector else add_slot_locator(data)
    bps = struct.unpack_from("<H", boot, 11)[0]
    reserved = struct.unpack_from("<H", boot, 14)[0]
    fats = boot[16]
    fat_size = struct.unpack_from("<I", boot, 36)[0]
    # Files have zero blocks too, so the zeros reach past the FAT to the last
    # cluster in use (DOS-268).
    cluster_bytes = boot[13] * bps
    fat = memoryview(data)[reserved * bps:(reserved + fat_size) * bps].cast("I")
    data_start = (reserved + fats * fat_size) * bps
    clusters = min(len(fat), (len(data) - data_start) // cluster_bytes + 2)
    last = max(c for c in range(2, clusters) if fat[c])
    zero_blocks = -(-(data_start + (last - 1) * cluster_bytes) // BLOCK)
    blocks = len(data) // BLOCK
    zero = bytes(BLOCK)
    extents = []
    for b in range(blocks):
        if data[b * BLOCK:(b + 1) * BLOCK] != zero:
            if extents and extents[-1][0] + extents[-1][1] == b:
                extents[-1][1] += 1
            else:
                extents.append([b, 1])
    with open(dst, "wb") as out:
        out.write(MAGIC + struct.pack("<QII", blocks, zero_blocks, len(extents)))
        for first, count in extents:
            out.write(struct.pack("<II", first, count))
        for first, count in extents:
            out.write(data[first * BLOCK:(first + count) * BLOCK])
    used = sum(c for _, c in extents)
    print(f"esp_sparse: {blocks} blocks, {used} with data in {len(extents)} extent(s), "
          f"zero region {zero_blocks} blocks")


if __name__ == "__main__":
    args = sys.argv[1:]
    selector = args[:1] == ["--selector"]
    if len(args) - selector != 2:
        sys.exit(__doc__)
    main(*args[selector:], selector)

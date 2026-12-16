#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Pack a FAT32 ESP image (`make esp-image`) into the installer's sparse format
(user/installer/src/image.rs): the zero blocks are left out, except that the
installer writes zeros over the whole reserved and FAT region.

Usage: esp_sparse.py <image> <output>
"""
import struct
import sys

BLOCK = 4096
MAGIC = b"TOREN-ESP-SPARSE"


def main(src, dst):
    data = open(src, "rb").read()
    if len(data) % BLOCK:
        sys.exit("esp_sparse: image size is not a multiple of 4 KiB")
    boot = data[:512]
    if boot[510:512] != b"\x55\xaa" or boot[82:90] != b"FAT32   ":
        sys.exit("esp_sparse: not a FAT32 image")
    bps = struct.unpack_from("<H", boot, 11)[0]
    reserved = struct.unpack_from("<H", boot, 14)[0]
    fats = boot[16]
    fat_size = struct.unpack_from("<I", boot, 36)[0]
    zero_blocks = -(-(reserved + fats * fat_size) * bps // BLOCK)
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
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])

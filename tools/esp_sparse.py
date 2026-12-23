#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Pack a FAT32 ESP image (`make esp-image`) into the installer's sparse format
(user/installer/src/image.rs): the zero blocks are left out, and the installer
writes zeros for them up to the end of the last cluster in use. Only the free
clusters after that keep what the disk held before (DOS-268). The header
also records where the bytes of `toren/boot.conf` lie in the image, so the
installer can write the user's language and keyboard layout there in place.

Usage: esp_sparse.py <image> <output>
"""
import struct
import sys

BLOCK = 4096
MAGIC = b"TOREN-ESP-SPARS2"
BOOT_CONF = ("TOREN", "BOOT.CONF")


def find_file(data, path):
    """Byte offset and size of a file in a FAT32 image, by long or short
    names, case-insensitive. The file must fit in one cluster, so its bytes
    are contiguous."""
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
            if is_dir or size == 0 or size > cluster_bytes:
                sys.exit(f"esp_sparse: {'/'.join(path)} must be a file within one cluster")
            return data_start + (cluster - 2) * cluster_bytes, size
        if not is_dir:
            sys.exit(f"esp_sparse: {name} is not a directory")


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
    conf_at, conf_len = find_file(data, BOOT_CONF)
    with open(dst, "wb") as out:
        out.write(MAGIC + struct.pack("<QIIQII", blocks, zero_blocks, len(extents), conf_at, conf_len, 0))
        for first, count in extents:
            out.write(struct.pack("<II", first, count))
        for first, count in extents:
            out.write(data[first * BLOCK:(first + count) * BLOCK])
    used = sum(c for _, c in extents)
    print(f"esp_sparse: {blocks} blocks, {used} with data in {len(extents)} extent(s), "
          f"zero region {zero_blocks} blocks, boot.conf at byte {conf_at} ({conf_len} bytes)")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])

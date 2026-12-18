#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Builds the test images in tests/images/ with each file system's own tools,
# so the reader is checked against what Linux, mtools and ntfs-3g write,
# not against itself. Needs root (ntfs-3g mounts through FUSE) and:
# e2fsprogs, dosfstools, mtools, exfatprogs, exfat-fuse, ntfs-3g, attr (setfattr),
# gzip, python3.
# The images are committed; rerun this only to change them.
set -eu
export LC_ALL=C.UTF-8 # mtools writes long names in the locale's charset
cd "$(dirname "$0")"
out=images
work=$(mktemp -d)
trap 'umount "$work/mnt" 2>/dev/null || true; rm -rf "$work"' EXIT
mkdir -p "$out" "$work/tree" "$work/mnt"

# The tree every image holds (tests/images.rs checks it).
python3 - "$work/tree" <<'PY'
import os, sys
root = sys.argv[1]
def pattern(n, seed):
    return bytes((i * 7 + i // 4096 + seed) % 256 for i in range(n))
def put(path, data):
    path = os.path.join(root, path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
put("hello.txt", b"Hello from Toren!\n")
put("empty.txt", b"")
put("Docs/L\u00e5ng fil med \u00e5\u00e4\u00f6 och \U0001F600.txt", "R\u00e4ksm\u00f6rg\u00e5s\n".encode())
put("Docs/sub/deep/pattern.bin", pattern(10000, 3))
put("big.bin", pattern(300 * 1024, 0))
for i in range(300):
    put("many/file number %03d with a long name.txt" % i, b"%d\n" % i)
PY

cp -a "$work/tree" "$work/fat"
mv "$work/fat/Docs/Lång fil med åäö och 😀.txt" "$work/fat/Docs/Lång fil med åäö och ☃☃.txt"
fat() { # name, size in MiB, mkfs.fat options
    img=$work/$1.img
    truncate -s "$2M" "$img"
    shift 2
    mkfs.fat "$@" -n TORENTEST "$img" >/dev/null
    export MTOOLS_SKIP_CHECK=1
    mcopy -s -i "$img" "$work/fat/"* ::/
    # Fragment big.bin whatever the allocator does: fill the volume except
    # for three holes that only together hold it, then write it.
    mdel -i "$img" ::/big.bin
    for f in hole1:100000 keep1:20000 hole2:100000 keep2:20000 hole3:150000; do
        head -c "${f#*:}" /dev/zero | mcopy -i "$img" - "::/${f%:*}"
    done
    free=$(mdir -i "$img" :: | python3 -c "import sys,re; print(int(re.sub(r'\D', '', [l for l in sys.stdin if 'bytes free' in l][0])))")
    head -c "$free" /dev/zero | mcopy -i "$img" - ::/rest
    mdel -i "$img" ::/hole1 ::/hole2 ::/hole3
    mcopy -i "$img" "$work/fat/big.bin" ::/big.bin
    mdel -i "$img" ::/keep1 ::/keep2 ::/rest
    mshowfat -i "$img" ::/big.bin | grep -q '> <' || { echo "big.bin is not fragmented" >&2; exit 1; }
    # mtools cannot write characters outside the BMP (it truncates them to one
    # UTF-16 unit), so the emoji went in as two snowmen: replace those two
    # units with the surrogate pair Windows and Linux write. Same length, and
    # the long-name checksum covers only the short name.
    python3 - "$img" <<'PY'
import sys
path = sys.argv[1]
data = bytearray(open(path, "rb").read())
snowman = "\u2603".encode("utf-16-le")
at = data.find(snowman + snowman)
assert at >= 0 and data.find(snowman, at + 4) < 0, "placeholder not found exactly once"
data[at:at + 4] = "\U0001F600".encode("utf-16-le")
open(path, "wb").write(data)
PY
    gzip -9n < "$img" > "$out/$(basename "$img").gz"
}
fat fat12 1 -F 12 -s 1
fat fat16 16 -F 16 -s 2
fat fat32 40 -F 32 -s 1

# ext4 with a symbolic link, a hash-indexed directory (many/) and extents.
cp -a "$work/tree" "$work/ext"
ln -s hello.txt "$work/ext/link"
truncate -s 8M "$work/ext4.img"
mkfs.ext4 -q -L torentest -E root_owner=0:0 -d "$work/ext" "$work/ext4.img"
gzip -9n < "$work/ext4.img" > "$out/ext4.img.gz"
truncate -s 4M "$work/ext2.img"
mkfs.ext2 -q -L torentest -d "$work/tree" "$work/ext2.img"
gzip -9n < "$work/ext2.img" > "$out/ext2.img.gz"

# exFAT through exfat-fuse (it needs a block device: a loop device), with
# big.bin fragmented the same way as on FAT.
truncate -s 8M "$work/exfat.img"
mkfs.exfat -L TORENTEST "$work/exfat.img" >/dev/null
loop=$(losetup -f --show "$work/exfat.img")
mount.exfat-fuse "$loop" "$work/mnt" >/dev/null
for f in $(ls "$work/tree"); do [ "$f" = big.bin ] || cp -r "$work/tree/$f" "$work/mnt/"; done
for f in hole1:100000 keep1:20000 hole2:100000 keep2:20000 hole3:150000; do
    head -c "${f#*:}" /dev/zero > "$work/mnt/${f%:*}"
done
free=$(df -B1 --output=avail "$work/mnt" | tail -1)
head -c "$free" /dev/zero > "$work/mnt/rest" 2>/dev/null || true
rm "$work/mnt/hole1" "$work/mnt/hole2" "$work/mnt/hole3"
cp "$work/tree/big.bin" "$work/mnt/big.bin"
rm "$work/mnt/keep1" "$work/mnt/keep2" "$work/mnt/rest"
# One more file written alone into free space: contiguous (tests/images.rs
# marks it NoFatChain and clears its FAT chain).
python3 -c "import sys; sys.stdout.buffer.write(bytes(range(256)) * 64)" > "$work/mnt/contiguous.bin"
umount "$work/mnt"
losetup -d "$loop"
fsck.exfat -n "$work/exfat.img" >/dev/null
gzip -9n < "$work/exfat.img" > "$out/exfat.img.gz"

# NTFS through ntfs-3g, plus one compressed file the reader must refuse.
truncate -s 16M "$work/ntfs.img"
mkntfs -q -F -f -L TORENTEST "$work/ntfs.img" >/dev/null 2>&1
ntfs-3g -o compression "$work/ntfs.img" "$work/mnt"
for i in 1 2 3; do head -c 20000 /dev/zero > "$work/mnt/filler$i"; done
rm "$work/mnt/filler2"
cp -r "$work/tree/"* "$work/mnt/"
rm "$work/mnt/filler1" "$work/mnt/filler3"
mkdir "$work/mnt/packed"
setfattr -n system.ntfs_attrib_be -v 0x00000810 "$work/mnt/packed"
python3 -c "import sys; sys.stdout.buffer.write(b'compress me ' * 4000)" > "$work/mnt/packed/compressed.txt"
umount "$work/mnt"
gzip -9n < "$work/ntfs.img" > "$out/ntfs.img.gz"
ls -l "$out"

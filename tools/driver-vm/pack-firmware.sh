#!/bin/sh
# pack-firmware.sh DIRECTORY ARCHIVE: the files in DIRECTORY as the archive that Toren reads, same bytes every time.
# Filled up to whole pages: Toren then uses it where the boot loader put it (kernel/src/programs.rs, `in_place`).
set -eu
archive=$(realpath "$2")
find "$1" -exec touch -hd @1767225600 {} +
(cd "$1" && find . -type f -printf '%P\n' | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) >"$archive.new"
truncate --size=%4096 "$archive.new"
mv "$archive.new" "$archive"

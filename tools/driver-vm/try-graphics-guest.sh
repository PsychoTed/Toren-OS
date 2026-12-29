#!/bin/sh
# try-graphics-guest.sh MESA FIRMWARE OUT: the RAM disk of a graphics guest inside Toren that tries the card it is lent (`try-graphics`),
# for the boot module `driver-vm-graphics-ramdisk`. MESA is a directory with libvulkan_nouveau.so, FIRMWARE one with lib/firmware's files. Its
# kernel is built with `graphics` alone.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mesa=$(realpath "$1") firmware=$(realpath "$2") out=$(realpath "$3")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
target=x86_64-unknown-linux-gnu
cargo build -q --locked --release --target $target --manifest-path "$here/try-graphics/Cargo.toml"
mkdir -p "$root/usr/lib" "$root/lib64" "$root/lib/firmware" "$root/dev" "$root/proc" "$root/sys"
install -m 755 "$here/try-graphics/target/$target/release/driver-vm-try-graphics" "$root/init"
touch "$root/in-toren"
cp "$mesa/libvulkan_nouveau.so" "$root/usr/lib/"
# The libraries that they need, from the computer that builds this.
LD_LIBRARY_PATH=${LIBRARIES:-} ldd "$root/init" "$root/usr/lib/libvulkan_nouveau.so" | awk '$2 == "=>" && $3 ~ /^\// { print $3 }' | sort -u |
    while read -r library; do cp -L "$library" "$root/usr/lib/"; done
cp -L /lib64/ld-linux-x86-64.so.2 "$root/lib64/"
cp -r "$firmware/." "$root/lib/firmware/"
strip --strip-unneeded "$root"/usr/lib/*.so*
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) | gzip -6n >"$out"
ls -l "$out"

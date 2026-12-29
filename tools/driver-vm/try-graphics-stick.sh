#!/bin/sh
# try-graphics-stick.sh KERNEL MESA FIRMWARE LIMINE OUT.img: a stick that starts Linux directly on a computer and tells which of its
# graphics units draw (`try-graphics`). KERNEL is built with graphics and try-graphics, MESA is a directory with libvulkan_*.so,
# FIRMWARE one with lib/firmware's files, LIMINE Limine's binaries. It has no driver for the disks inside the computer, and writes
# its log to its own partition TOREN-GPU.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
kernel=$(realpath "$1") mesa=$(realpath "$2") firmware=$(realpath "$3") limine=$(realpath "$4") out=$(realpath "$5")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
target=x86_64-unknown-linux-gnu
cargo build -q --locked --release --target $target --manifest-path "$here/try-graphics/Cargo.toml"
root=$work/root
mkdir -p "$root/usr/lib" "$root/lib64" "$root/lib/firmware" "$root/dev" "$root/proc" "$root/sys"
install -m 755 "$here/try-graphics/target/$target/release/driver-vm-try-graphics" "$root/init"
cp "$mesa"/libvulkan_*.so "$root/usr/lib/"
# The libraries that they need, from the computer that builds this.
LD_LIBRARY_PATH=${LIBRARIES:-} ldd "$root/init" "$root"/usr/lib/libvulkan_*.so | awk '$2 == "=>" && $3 ~ /^\// { print $3 }' | sort -u |
    while read -r library; do cp -L "$library" "$root/usr/lib/"; done
cp -L /lib64/ld-linux-x86-64.so.2 "$root/lib64/"
cp -r "$firmware/." "$root/lib/firmware/"
strip --strip-unneeded "$root"/usr/lib/*.so*
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) | gzip -6n >"$work/ramdisk"
cat >"$work/limine.conf" <<C
timeout: 5
/Toren graphics test
    protocol: linux
    path: boot():/linux
    module_path: boot():/ramdisk
    cmdline: ${CMDLINE:-} quiet loglevel=4 LD_LIBRARY_PATH=/usr/lib nouveau.debug=bios=debug,gsp=debug

/Without the IOMMU, if the first stops
    protocol: linux
    path: boot():/linux
    module_path: boot():/ramdisk
    cmdline: ${CMDLINE:-} loglevel=7 LD_LIBRARY_PATH=/usr/lib nouveau.debug=bios=debug,gsp=debug intel_iommu=off amd_iommu=off
C
# One partition to start from, one for the log, and room for the start code of computers without UEFI.
size=$(( ($(stat -c %s "$kernel") + $(stat -c %s "$work/ramdisk")) / 1048576 + 48 ))
mformat -C -i "$work/start.img" -T $((size * 2048)) -h 64 -s 32 -F -v TOREN-START ::
mmd -i "$work/start.img" ::/EFI ::/EFI/BOOT ::/limine
mcopy -i "$work/start.img" "$kernel" ::/linux
mcopy -i "$work/start.img" "$work/ramdisk" ::/ramdisk
mcopy -i "$work/start.img" "$work/limine.conf" "$limine/limine-bios.sys" ::/limine/
mcopy -i "$work/start.img" "$limine/BOOTX64.EFI" ::/EFI/BOOT/
mformat -C -i "$work/log.img" -T $((64 * 2048)) -h 64 -s 32 -F -v TOREN-GPU ::
rm -f "$out"
truncate -s $((size + 64 + 3))M "$out"
sgdisk -o -n 1:4096:+${size}M -t 1:ef00 -c 1:TOREN-START -n 2:0:+64M -t 2:0700 -c 2:TOREN-GPU -n 3:2048:4095 -t 3:ef02 -c 3:BIOS-BOOT "$out" >/dev/null
dd if="$work/start.img" of="$out" bs=1M seek=2 conv=notrunc status=none
dd if="$work/log.img" of="$out" bs=1M seek=$((size + 2)) conv=notrunc status=none
"$limine/limine" bios-install "$out"
ls -l "$out"

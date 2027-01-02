#!/bin/sh
# build-graphics.sh WORK MESA FIRMWARE OUT: the RAM disk of the graphics guest, for the boot module `driver-vm-graphics-ramdisk`. MESA is a
# directory with Mesa's libvulkan_*.so, FIRMWARE one with lib/firmware's files (it can be empty). WORK keeps the parts. The guest's
# kernel is built with `graphics`.
#
# In it lie our first program, the firmware and `system.erofs`, a file system with all the rest. Linux reads that where it lies, unpacks what is used
# and forgets it again when memory is short, so a large driver does not cost its whole size. PACK is how it is packed.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
work=$(realpath "$1") mesa=$(realpath "$2") firmware=$(realpath "$3") out=$(realpath "$4")
[ -e "$work/renderer/root/usr/bin/virgl_render_server" ] || "$here/build-renderer.sh" "$work/renderer"
usr=$work/usr root=$work/root
rm -rf "$usr" "$root"
mkdir -p "$usr/share/vulkan/icd.d" "$root/etc" "$root/dev" "$root/proc" "$root/sys" "$root/tmp" "$root/usr" "$root/lib/firmware"
cp -r "$work/renderer/root/usr/." "$usr/"
for driver in "$mesa"/libvulkan_*.so; do
    name=${driver##*/}
    cp -L "$driver" "$usr/lib/"
    printf '{"file_format_version":"1.0.0","ICD":{"library_path":"/usr/lib/%s","api_version":"1.4.0"}}\n' "$name" \
        >"$usr/share/vulkan/icd.d/${name%.so}.json"
done
# The library that finds the driver, which is opened by name, and what they all need, from the computer that builds this.
cp -L "$(ldconfig -p | awk '/libvulkan\.so\.1 .*x86-64/ { print $NF; exit }')" "$usr/lib/libvulkan.so.1"
# shellcheck disable=SC2046
LD_LIBRARY_PATH=$usr/lib${LIBRARIES:+:$LIBRARIES} ldd "$usr"/bin/* "$usr"/lib/*.so* |
    awk '$2 == "=>" && $3 ~ /^\// { print $3 }' | sort -u |
    while read -r library; do [ -e "$usr/lib/${library##*/}" ] || cp -L "$library" "$usr/lib/"; done
cp -L /lib64/ld-linux-x86-64.so.2 "$usr/lib/"
strip --strip-unneeded "$usr"/lib/*.so* "$usr"/bin/*
chmod -R a+rX "$usr"

target=x86_64-unknown-linux-musl
RUSTFLAGS="--remap-path-prefix=$here=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo" \
    cargo build -q --locked --release --target $target --manifest-path "$here/graphics/Cargo.toml"
install -m 755 "${CARGO_TARGET_DIR:-$here/graphics/target}/$target/release/driver-vm-graphics" "$root/init"
cp "$work/renderer/root/etc/venus.capset" "$root/etc/"
# The card's driver asks for these before our program has opened the file system.
cp -r "$firmware/." "$root/lib/firmware/"
ln -s usr/lib "$root/lib64"
mkfs.erofs --quiet -z"${PACK:-lz4hc,12}" -C65536 -Efragments,ztailpacking --all-root -T1767225600 \
    -U 00000000-0000-0000-0000-000000000000 "$root/system.erofs" "$usr"
find "$root" -exec touch -hd @1767225600 {} +
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) | gzip -1n >"$out"
ls -l "$out"

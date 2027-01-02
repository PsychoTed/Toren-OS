#!/bin/sh
# build-graphics-release.sh WORK OUT: the driver package for NVIDIA's cards (ADR-0071, section 3), and what must go with it when it is handed out.
# Into OUT: `driver-graphics-nvidia-linux`, `-ramdisk`, `-licenses.txt`, and `-sources.tar`, which has the source of every part with a license that
# asks for it, and our build scripts. WORK keeps the parts. Run on Ubuntu with its newest packages: some of its libraries go along, and it keeps the
# source of the newest version only.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1" "$2"
work=$(realpath "$1") out=$(realpath "$2")
name=driver-graphics-nvidia
# The toolchain of rust-toolchain.toml, wherever this was started.
cd "$here"

"$here/fetch-source.sh" "$work/linux"
"$here/build-kernel.sh" "$work/linux" "$work/guest" graphics
"$here/build-nvk.sh" "$work/nvk"
"$here/fetch-graphics-firmware.sh" "$work/nvidia"
"$here/build-graphics.sh" "$work/parts" "$work/nvk" "$work/nvidia/lib/firmware" "$out/$name-ramdisk"
cp "$work/guest/arch/x86/boot/bzImage" "$out/$name-linux"

# The libraries that build-graphics.sh took from Ubuntu. One that no package has stops this.
packages=$work/packages
for library in "$work"/parts/usr/lib/*.so*; do
    library=${library##*/}
    case $library in libvulkan_nouveau.so | libvirglrenderer.so.1) continue ;; esac
    path=$(ldconfig -p | awk -v name="$library" '$1 == name && /x86-64/ { print $NF; exit }')
    found=$(dpkg-query --search "$(realpath "$path")")
    echo "${found%%:*}"
done >"$packages.all"
sort -u "$packages.all" >"$packages"
[ "$(wc -l <"$packages")" -gt 5 ]

sources=$work/sources
rm -rf "$sources"
mkdir -p "$sources/libraries" "$sources/tools/driver-vm" "$sources/user"
ln "$work/linux.tar.gz" "$sources/linux.tar.gz"
ln "$work/guest/.config" "$sources/linux.config"
ln "$work/nvk/mesa.tar.xz" "$sources/mesa.tar.xz"
ln "$work/parts/renderer/virglrenderer.tar.bz2" "$sources/virglrenderer.tar.bz2"
(cd "$here" && tar -c --exclude=target .) | tar -x -C "$sources/tools/driver-vm"
# Our program shares it with Toren.
cp "$here/../../user/graphics-link.rs" "$sources/user/"
# shellcheck disable=SC2046
"$here/fetch-library-sources.sh" "$work/apt" "$sources/libraries" $(cat "$packages")
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@1767225600 -cf "$out/$name-sources.tar" -C "$work" sources

rust=$(rustc --print sysroot)/share/doc/rust
part() {
    printf '\n\n======== %s ========\n\n' "$1"
    shift
    cat "$@"
}
{
    cat "$here/licenses-graphics.txt"
    part "Linux" "$work/linux/COPYING" "$work/linux/LICENSES/preferred/GPL-2.0" "$work/linux/LICENSES/exceptions/Linux-syscall-note"
    part "Mesa" "$work/nvk/source/docs/license.rst" "$work"/nvk/source/licenses/MIT "$work"/nvk/source/licenses/BSL-1.0 "$work"/nvk/source/licenses/SGI-B-2.0
    part "rustc-hash" "$work"/nvk/source/subprojects/rustc-hash-*/LICENSE-MIT
    part "virglrenderer" "$work/parts/renderer/source/COPYING"
    while read -r package; do part "$package" "/usr/share/doc/$package/copyright"; done <"$packages"
    for license in Apache-2.0 GPL-2 GPL-3 LGPL-2.1 LGPL-3; do part "$license" "/usr/share/common-licenses/$license"; done
    part "MIT (the Rust standard library, the crate libc and our first program)" "$rust/licenses/MIT.txt"
    part "NVIDIA's firmware" "$work/nvidia/lib/firmware/nvidia/LICENCE.nvidia"
} >"$out/$name-licenses.txt"
(cd "$out" && sha384sum "$name-linux" "$name-ramdisk" "$name-licenses.txt" "$name-sources.tar" >SHA384SUMS.txt)
ls -l "$out"

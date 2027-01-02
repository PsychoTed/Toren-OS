#!/bin/sh
# build-renderer.sh OUT: virglrenderer, whose render processes draw for Toren's programs in the graphics guest, into OUT/root/usr, and what
# its Venus can do into OUT/root/etc. From the source of 1.3.0 as Ubuntu publishes it, and virglrenderer.patch.
# Needs meson, ninja, and the headers of libdrm, libepoxy and Vulkan.
set -eu
url=https://archive.ubuntu.com/ubuntu/pool/main/v/virglrenderer/virglrenderer_1.3.0.orig.tar.bz2
sum=088040d130eaa0458a978fe7867fbfb1fcf1fdff52bf3b27a00658828bc4189f
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(realpath "$1")
curl --fail --silent --show-error --location --output "$out/virglrenderer.tar.bz2" "$url"
echo "$sum  $out/virglrenderer.tar.bz2" | sha256sum --check
export SOURCE_DATE_EPOCH=1767225600 LC_ALL=C
src=$out/source
rm -rf "$src" "$out/build" "$out/install" "$out/root"
mkdir -p "$src" "$out/root/usr/bin" "$out/root/usr/lib" "$out/root/etc"
tar -xjf "$out/virglrenderer.tar.bz2" -C "$src" --strip-components=1
patch -d "$src" -p1 --quiet <"$here/virglrenderer.patch"
map="-ffile-prefix-map=$src=. -ffile-prefix-map=$out=."
# The library has the prefix in it, so that is the same everywhere.
if ! { meson setup "$out/build" "$src" --prefix=/usr --libdir=lib --buildtype=release -Dvenus=true -Dplatforms=egl -Dc_args="$map" &&
    DESTDIR=$out/install ninja -C "$out/build" -j"${JOBS:-$(nproc)}" install; } >"$out/build.log" 2>&1; then
    tail -20 "$out/build.log"
    exit 1
fi
install=$out/install/usr
cc -O2 -I"$install/include/virgl" -o "$out/capset" "$here/capset.c" -L"$install/lib" -lvirglrenderer
LD_LIBRARY_PATH=$install/lib "$out/capset" >"$out/root/etc/venus.capset"
cp "$install/libexec/virgl_render_server" "$out/root/usr/bin/"
cp -L "$install/lib/libvirglrenderer.so.1" "$out/root/usr/lib/"
ls -l "$out"/root/*/* "$out"/root/usr/*/*

#!/bin/bash
# build.sh OUT: the X server that apps for X11 get (ADR-0077), as two Linux programs, into OUT/root: Xwayland and xwayland-satellite. From the
# source of the two and of what they need that Flathub's runtimes do not have, each with a fixed checksum. The rest is the runtime's: see `needs`.
# Needs meson, ninja, make, pkg-config, clang, Rust, and the headers of pixman, libdrm, gbm, epoxy, OpenSSL, libxkbfile, xshmfence, zlib and xcb.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(realpath "$1")
jobs=${JOBS:-$(nproc)}
# This compiler and no other, so that the programs have the checksums of server.txt.
export SOURCE_DATE_EPOCH=1767225600 LC_ALL=C RUSTUP_TOOLCHAIN=1.101.0 CC=gcc-13
# Libraries of the runtime that the programs may ask for.
needs='libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2 libpixman-1.so.0 libdrm.so.2 libgbm.so.1 libepoxy.so.0 libcrypto.so.3 libxkbfile.so.1
    libxshmfence.so.1 libz.so.1 libffi.so.8 libxcb.so.1 libxcb-composite.so.0 libxcb-randr.so.0 libxcb-res.so.0
    libxcb-cursor.so.0 libGL.so.1 libXau.so.6'

rm -rf "$out/src" "$out/build" "$out/deps" "$out/root"
mkdir -p "$out/src" "$out/build" "$out/deps" "$out/root" "$out/fetched"
while read -r name sum path; do
    [ -n "$name" ] || continue
    archive=$out/fetched/${path##*/}
    if ! echo "$sum  $archive" | sha256sum --check --status 2>/dev/null; then
        "$here/../driver-vm/fetch-ubuntu.sh" "$path" "$sum" "$archive"
    fi
    mkdir "$out/src/$name"
    tar -xf "$archive" -C "$out/src/$name" --strip-components=1 --no-same-owner
done <"$here/sources.txt"
python3 -I "$here/fetch-satellite.py" "$out/src/satellite"

export PKG_CONFIG_PATH=$out/deps/lib/pkgconfig:$out/deps/share/pkgconfig
export CFLAGS="-O2 -fPIC -fstack-protector-strong -D_FORTIFY_SOURCE=2 -ffile-prefix-map=$out=."
# No build ID: it also depends on what `strip` takes away.
export LDFLAGS='-Wl,-z,relro,-z,now,--build-id=none'
run() {
    "$@" >"$out/build.log" 2>&1 || {
        tail -30 "$out/build.log"
        exit 1
    }
}
with_meson() {
    local name=$1
    shift
    run meson setup "$out/build/$name" "$out/src/$name" --prefix="$out/deps" --libdir=lib --buildtype=plain --default-library=static "$@"
    run ninja -C "$out/build/$name" -j"$jobs" install
}
with_make() {
    local name=$1
    shift
    mkdir "$out/build/$name"
    cd "$out/build/$name"
    run "$out/src/$name/configure" --prefix="$out/deps" --disable-shared --enable-static "$@"
    run make -j"$jobs" install
    cd "$out"
}
with_meson xorgproto
with_make xtrans
# Else the folder with fonts depends on whether this computer has `xfonts-utils`.
fonts=/usr/share/fonts/X11
with_make libfontenc --with-fontrootdir=$fonts
with_make libxfont --disable-freetype --disable-fc --disable-devel-docs --without-xmlto --without-fop
# What a library inside the program needs, the program needs.
sed -i 's/^\(Requires\|Libs\)\.private:/\1:/; /^Requires: *$/d' "$out"/deps/lib/pkgconfig/*font*.pc
sed -i 's/shared_library(/library(/' "$out/src/libxcvt/lib/meson.build"
with_meson libxcvt
with_meson wayland -Dtests=false -Ddocumentation=false -Ddtd_validation=false
# Not the network, and no login over it. The runtime has the keyboard's files.
with_meson xwayland --bindir="$out/root" -Dxvfb=false -Dglamor=true -Dxdmcp=false -Dxdm-auth-1=false -Dipv6=false -Dlisten_tcp=false -Dsha1=libcrypto -Dfontrootdir=$fonts \
    -Dxselinux=false -Dxwayland_ei=false -Dlibdecor=false -Dsystemd_notify=false -Dlibunwind=false -Ddocs=false -Ddevel-docs=false \
    -Dxkb_dir=/usr/share/X11/xkb -Dxkb_bin_dir=/usr/bin -Dxkb_output_dir=/tmp -Dc_link_args="$LDFLAGS"

cd "$out/src/satellite"
RUSTFLAGS="--remap-path-prefix=$out=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=." CARGO_TARGET_DIR=$out/build/satellite \
    CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_PANIC=abort CARGO_PROFILE_RELEASE_OPT_LEVEL=s \
    VERGEN_GIT_DESCRIBE=v0.8.3 run cargo build --locked --release --no-default-features
cp "$out/build/satellite/release/xwayland-satellite" "$out/root/"
strip "$out/root"/*
for program in "$out/root"/*; do
    for library in $(objdump -p "$program" | awk '$1 == "NEEDED" { print $2 }'); do
        [[ " $(echo $needs) " == *" $library "* ]] || { echo "$program needs $library, which the runtimes may not have" >&2; exit 1; }
    done
done
ls -l "$out/root"

#!/bin/bash
# build-release.sh WORK OUT: the X server that a Toren image carries (ADR-0077), and what must go with it when it is handed out. Into OUT:
# `xwayland`, `xwayland-satellite`, `x11-licenses.txt` and `x11-sources.tar`, which has their whole source and our build scripts.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1" "$2"
work=$(realpath "$1") out=$(realpath "$2")
"$here/build.sh" "$work"
cp "$work/root/Xwayland" "$out/xwayland"
cp "$work/root/xwayland-satellite" "$out/xwayland-satellite"

sources=$work/sources
rm -rf "$sources"
mkdir -p "$sources/x11"
cp "$work"/fetched/* "$sources/"
cp "$here"/* "$sources/x11/"
cp "$here/../driver-vm/fetch-ubuntu.sh" "$sources/"
python3 -I "$here/fetch-satellite.py" "$sources/xwayland-satellite"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@1767225600 --mode=u+rw,go=u-w -cf "$out/x11-sources.tar" \
    -C "$sources" --transform='s,^\.,x11-sources,' .
RUSTUP_TOOLCHAIN=1.101.0 python3 -I "$here/licenses.py" "$work/src" "$out/x11-licenses.txt"
(cd "$out" && sha256sum xwayland xwayland-satellite x11-licenses.txt x11-sources.tar >SHA256SUMS.txt)
cat "$out/SHA256SUMS.txt"

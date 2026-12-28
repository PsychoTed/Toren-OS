#!/bin/sh
# Builds the guest kernel: build-kernel.sh SOURCE OUT FRAGMENT...
# Fixed name, time and paths, so that two builds give the same bytes with the same compiler.
set -eu
src=$1 out=$2
shift 2
here=$(cd "$(dirname "$0")" && pwd)
export KBUILD_BUILD_USER=toren KBUILD_BUILD_HOST=toren KBUILD_BUILD_VERSION=1
export KBUILD_BUILD_TIMESTAMP='2026-01-01 00:00:00 UTC' SOURCE_DATE_EPOCH=1767225600 LC_ALL=C
mkdir -p "$out"
# make -C reads a relative O= from the source directory, so both paths are made absolute.
src=$(cd "$src" && pwd) out=$(cd "$out" && pwd)
make -s -C "$src" O="$out" tinyconfig
fragments=
for f in base "$@"; do fragments="$fragments $here/$f.config"; done
# shellcheck disable=SC2086
"$src/scripts/kconfig/merge_config.sh" -m -O "$out" "$out/.config" $fragments >"$out/merge.log"
make -s -C "$src" O="$out" olddefconfig
# Every option asked for must be there: Kconfig drops one silently when something it needs is off.
# shellcheck disable=SC2086
missing=$(cat $fragments | grep '^CONFIG_' | grep -vxF -f "$out/.config" || true)
if [ -n "$missing" ]; then echo "not set:"; echo "$missing"; exit 1; fi
make -s -C "$src" O="$out" -j"${JOBS:-$(nproc)}" KCFLAGS="-ffile-prefix-map=$src=. -ffile-prefix-map=$out=." bzImage
ls -l "$out/arch/x86/boot/bzImage"

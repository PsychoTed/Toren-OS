#!/bin/sh
# fetch-graphics-firmware.sh OUT: the firmware that nouveau loads into NVIDIA's cards of the RTX 20 and GTX 16 series, unmodified, with its
# license, into OUT/lib/firmware, for build-graphics.sh. The terms let it go along with a system under an open source license
# ("Graphics" in docs/DRIVER_VM.md). It stays packed: Linux unpacks it when the card needs it.
# The RTX 30 and 40 series have one of 52 MB, which has no room in the RAM disk.
set -eu
# Ubuntu's archive as it was on a day: it stays there when the package has a newer version.
snapshot=https://snapshot.ubuntu.com/ubuntu/20261229T000000Z
package=linux-firmware-nvidia-graphics
# This one has run on an RTX 2060.
sum=994a42b479b3e1bb2e8cc8e3b130a6428f79ac7eef0410bd6f92029dd4596fc3
# The newest that Linux 6.18 takes, for the processor that runs most of the driver on the card.
version=570.144
mkdir -p "$1"
out=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl --fail --silent --show-error --location --output "$work/package.deb" \
    "$snapshot/pool/main/l/$package/${package}_20260319.git217ca6e4-0ubuntu1_all.deb"
echo "$sum  $work/package.deb" | sha256sum --check
dpkg-deb --extract "$work/package.deb" "$work/files"
from=$work/files/usr/lib/firmware/nvidia to=$out/lib/firmware/nvidia
rm -rf "${out:?}/lib"
mkdir -p "$to"
# Much is the same for all cards, and links lead there.
for card in tu102 tu104 tu106 tu116 tu117; do cp -a "$from/$card" "$to/"; done
# Of the older version only what the newer one leads to.
find "$to" -name '*-[0-9]*' ! -name "*-$version.bin.zst" ! -name 'bootloader-*' -delete
gzip -dc "$work/files/usr/share/doc/$package/licenses/LICENCE.nvidia.gz" >"$to/LICENCE.nvidia"
# Some links lead to files that older cards have too.
missing() { find "$to" -xtype l; }
while [ -n "$(missing)" ]; do
    missing | while read -r link; do
        target=$(realpath -m "$link")
        mkdir -p "${target%/*}"
        # Copying fails, and so does this, if the package does not have it either.
        [ -e "$target" ] || cp -a "$from/${target#"$to"/}" "$target"
    done
done
for card in tu102 tu104 tu106 tu116 tu117; do
    for file in gsp booter_load booter_unload bootloader; do
        zstd --quiet --test <"$to/$card/gsp/$file-$version.bin.zst"
    done
done
du -sh "$to"

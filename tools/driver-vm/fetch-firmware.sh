#!/bin/sh
# fetch-firmware.sh OUT: the firmware that the guest's cards load, unmodified, with its license, into OUT/lib/firmware.
# From Ubuntu's package of linux-firmware. Today only the Surface Pro 2's Wi-Fi (Marvell 88W8797 on USB).
set -eu
package=linux-firmware-marvell-wireless_20260319.git217ca6e4-0ubuntu1_all.deb
url=http://archive.ubuntu.com/ubuntu/pool/main/l/linux-firmware-marvell-wireless/$package
sum=d2c8aa87c981bd09f1bab833fe52a47c8eda079d51939cd9ac2771e5ad104c88
mkdir -p "$1"
out=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl --fail --silent --show-error --location --output "$work/package.deb" "$url"
echo "$sum  $work/package.deb" | sha256sum --check
dpkg-deb --extract "$work/package.deb" "$work/files"
rm -rf "$out/lib"
mkdir -p "$out/lib/firmware/mrvl"
zstd --quiet --decompress "$work/files/usr/lib/firmware/mrvl/usb8797_uapsta.bin.zst" -o "$out/lib/firmware/mrvl/usb8797_uapsta.bin"
# Its terms want this next to it, wherever it goes.
gzip -dc "$work/files/usr/share/doc/linux-firmware-marvell-wireless/licenses/LICENCE.Marvell.gz" >"$out/lib/firmware/mrvl/LICENCE.Marvell"
ls -l "$out/lib/firmware/mrvl"

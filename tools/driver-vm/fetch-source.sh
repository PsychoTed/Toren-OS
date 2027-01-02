#!/bin/sh
# fetch-source.sh DIR: the Linux source the guest is built from, checked, into DIR.
# A long-term version (6.18, with fixes until December 2028, kernel.org plans) from the repository of
# its maintainer. A new version: change both lines, and rerun the driver VM's tests.
set -eu
version=6.18.71
# Of the unpacked archive: GitHub may pack the same files anew.
sum=e5e42861b1ad7dea2f9cbc1530684276422d2707acf71f6dbe626195883b708e
mkdir -p "$1"
curl --fail --silent --show-error --location --output "$1.tar.gz" \
    "https://codeload.github.com/gregkh/linux/tar.gz/refs/tags/v$version"
gzip -dc "$1.tar.gz" >"$1.tar"
echo "$sum  $1.tar" | sha256sum --check
tar -xf "$1.tar" -C "$1" --strip-components=1
rm "$1.tar"
# Our first change. Only IP uses this file, and 6.18 does not link without IP while it is there. Linux 7.0 has moved it.
file=$1/net/core/Makefile
sed -i 's/^\(obj-y := .*\) request_sock\.o /\1 /' "$file"
if grep -q 'request_sock\.o' "$file"; then
    echo "fetch-source.sh: $file has changed" >&2
    exit 1
fi
# The second: our driver for the memory of the programs that draw. Only the graphics guest has it.
here=$(cd "$(dirname "$0")" && pwd)
cp "$here/toren-area.c" "$1/drivers/misc/"
# shellcheck disable=SC2016
echo 'obj-$(CONFIG_DRM_NOUVEAU) += toren-area.o' >>"$1/drivers/misc/Makefile"

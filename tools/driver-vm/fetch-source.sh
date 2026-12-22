#!/bin/sh
# fetch-source.sh DIR: the unmodified Linux source the guest is built from, checked, into DIR.
# Linux 7.0 as Ubuntu 26.04 publishes it (`linux_7.0.0.orig.tar.gz`, the upstream tree without
# Ubuntu's patches). A release will use a long-term version from kernel.org (docs/DRIVER_VM.md).
set -eu
url=http://archive.ubuntu.com/ubuntu/pool/main/l/linux/linux_7.0.0.orig.tar.gz
sum=c6343795c8c7e4feff55f5b309365c8e0eaf49cd6abcb412e32315313f149536
mkdir -p "$1"
curl --fail --silent --show-error --location --output "$1.tar.gz" "$url"
echo "$sum  $1.tar.gz" | sha256sum --check
tar -xzf "$1.tar.gz" -C "$1" --strip-components=1

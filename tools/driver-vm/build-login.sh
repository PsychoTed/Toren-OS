#!/bin/sh
# build-login.sh OUT: the Wi-Fi login program `wpa_supplicant` into OUT, and `hostapd` (an access
# point, only for try-wifi.sh). Both from the unmodified source of wpa_supplicant 2.11 as Ubuntu
# publishes it, apart from the one line below. Linked statically with this machine's libnl,
# OpenSSL and C library.
set -eu
url=http://archive.ubuntu.com/ubuntu/pool/main/w/wpa/wpa_2.11.orig.tar.xz
sum=9f1109e2aef8e591004bec8e9d8dd363be61c2edaf99f4cc14e35b74316d5a45
mkdir -p "$1"
out=$(realpath "$1")
curl --fail --silent --show-error --location --output "$out/source.tar.xz" "$url"
echo "$sum  $out/source.tar.xz" | sha256sum --check
export SOURCE_DATE_EPOCH=1767225600 LC_ALL=C
build() {
    src=$out/source-$1
    rm -rf "$src"
    mkdir "$src"
    tar -xJf "$out/source.tar.xz" -C "$src" --strip-components=1
    # The guest's Linux has no IP. This socket only carries requests about network cards, for which
    # any kind of network socket will do.
    file=$src/src/drivers/driver_nl80211.c
    sed -i 's/ioctl_sock = socket(PF_INET, SOCK_DGRAM, 0)/ioctl_sock = socket(PF_PACKET, SOCK_DGRAM, 0)/' "$file"
    grep -q 'ioctl_sock = socket(PF_PACKET' "$file"
    cat >"$src/$1/.config" <<EOF
CONFIG_DRIVER_NL80211=y
CONFIG_LIBNL32=y
CONFIG_SAE=y
CONFIG_TLS=openssl
CONFIG_GETRANDOM=y
CONFIG_NO_RANDOM_POOL=y
$2
EOF
    if ! make -C "$src/$1" -j"${JOBS:-$(nproc)}" "$1" LDFLAGS="-static -Wl,--gc-sections" \
        EXTRA_CFLAGS="-Os -ffunction-sections -fdata-sections -ffile-prefix-map=$src=." >"$out/$1.log" 2>&1; then
        tail -20 "$out/$1.log"
        exit 1
    fi
    strip -o "$out/$1" "$src/$1/$1"
    ls -l "$out/$1"
}
build wpa_supplicant "CONFIG_BACKEND=file
CONFIG_CTRL_IFACE=y
CONFIG_NO_CONFIG_WRITE=y"
build hostapd ""

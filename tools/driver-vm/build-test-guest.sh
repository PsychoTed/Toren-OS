#!/bin/sh
# build-test-guest.sh WORK: after build-release.sh, the same guest with an imitated access point, for
# `make test-driver-vm-wifi`: WORK/ap/arch/x86/boot/bzImage, WORK/initramfs-ap.gz and WORK/firmware-ap. And one that attacks Toren with the network
# card it is lent, for `make test-driver-vm-attack`: WORK/attack/arch/x86/boot/bzImage and WORK/initramfs-attack.gz.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath "$1")
target=${CARGO_TARGET_DIR:-$here/try-ap/target}
"$here/build-kernel.sh" "$work/linux" "$work/ap" net reference wifi-usb pci try-ap
cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/try-ap/Cargo.toml"
install -D "$target/x86_64-unknown-linux-musl/release/driver-vm-try-ap" "$work/first/init"
"$here/build-initramfs.sh" "$work/initramfs-ap.gz" "$work/first/init" "$work/login/wpa_supplicant" "$work/login/hostapd"
# What the test guest asks Toren for: larger than a page, and not the same all over.
rm -rf "$work/firmware-try"
mkdir -p "$work/firmware-try/toren"
seq 1 200000 | zstd --quiet >"$work/firmware-try/toren/try.bin.zst"
"$here/pack-firmware.sh" "$work/firmware-try" "$work/firmware-ap"
target=${CARGO_TARGET_DIR:-$here/try-lend/target}
"$here/build-kernel.sh" "$work/linux" "$work/attack" net wifi-usb pci try-lend
cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/try-lend/Cargo.toml"
install -D "$target/x86_64-unknown-linux-musl/release/driver-vm-try-lend" "$work/attacker/init"
"$here/build-initramfs.sh" "$work/initramfs-attack.gz" "$work/attacker/init"

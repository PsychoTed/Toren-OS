#!/bin/sh
# build-test-guest.sh WORK: after build-release.sh, the same guest with an imitated access point, for
# `make test-driver-vm-wifi`: WORK/ap/arch/x86/boot/bzImage and WORK/initramfs-ap.gz.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath "$1")
target=${CARGO_TARGET_DIR:-$here/try-ap/target}
"$here/build-kernel.sh" "$work/linux" "$work/ap" reference wifi-usb pci try-ap
cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/try-ap/Cargo.toml"
install -D "$target/x86_64-unknown-linux-musl/release/driver-vm-try-ap" "$work/first/init"
"$here/build-initramfs.sh" "$work/initramfs-ap.gz" "$work/first/init" "$work/login/wpa_supplicant" "$work/login/hostapd"

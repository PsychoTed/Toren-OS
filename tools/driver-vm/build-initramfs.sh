#!/bin/sh
# build-initramfs.sh OUT.cpio.gz [PROGRAM|DIRECTORY...]: the init program, the given ones and what is in the
# given directories, same bytes every time. For Wi-Fi: the `wpa_supplicant` that build-login.sh makes, and the
# directory of fetch-firmware.sh. A program called `init` runs first, and starts ours as /driver-vm-init.
# GUEST=sound: the init program of the sound guest instead (the directory `sound`).
set -eu
out=$(realpath "$1")
shift
here=$(cd "$(dirname "$0")" && pwd)
guest=${GUEST:-init}
target=${CARGO_TARGET_DIR:-$here/$guest/target}
RUSTFLAGS="--remap-path-prefix=$here=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo" \
    cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/$guest/Cargo.toml"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
for extra in "$@"; do
    if [ -d "$extra" ]; then
        cp -r --no-preserve=all "$extra/." "$root/"
    else
        install -m 755 "$extra" "$root/"
    fi
done
[ -e "$root/init" ] && ours=driver-vm-init || ours=init
install -m 755 "$target/x86_64-unknown-linux-musl/release/driver-vm-$guest" "$root/$ours"
# /dev/console, for the lines before /dev is mounted, is in the archive that every Linux kernel has built in.
find "$root" -exec touch -hd @1767225600 {} +
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) | gzip -9n >"$out"
ls -l "$out"

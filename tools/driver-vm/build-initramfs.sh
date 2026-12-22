#!/bin/sh
# build-initramfs.sh OUT.cpio.gz: the init program as the only file, same bytes every time.
set -eu
out=$(realpath "$1")
here=$(cd "$(dirname "$0")" && pwd)
target=${CARGO_TARGET_DIR:-$here/init/target}
RUSTFLAGS="--remap-path-prefix=$here=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo" \
    cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/init/Cargo.toml"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -m 755 "$target/x86_64-unknown-linux-musl/release/driver-vm-init" "$root/init"
mkdir -m 755 "$root/dev"
# A console before /dev is mounted, or the first lines go nowhere.
mknod -m 600 "$root/dev/console" c 5 1
find "$root" -exec touch -hd @1767225600 {} +
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --quiet --owner 0:0 --reproducible) | gzip -9n >"$out"
ls -l "$out"

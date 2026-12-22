#!/bin/sh
# try.sh KERNEL INITRAMFS: boots the guest in plain QEMU (a kernel built with reference.config)
# with an imitated Intel card on one side and Toren's own network code on the other.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mac=52:54:00:12:34:56
cargo build -q --locked --release --manifest-path "$here/peer/Cargo.toml"
peer=${CARGO_TARGET_DIR:-$here/peer/target}/release/driver-vm-peer
log=$(mktemp)
qemu-system-x86_64 -M q35 -cpu max -m "${MEM:-64}" -nodefaults -display none -no-reboot \
    -kernel "$1" -initrd "$2" -append "console=ttyS0 quiet" -serial "file:$log" \
    -netdev user,id=world -device "e1000e,netdev=world,mac=$mac" \
    -netdev dgram,id=toren,local.type=inet,local.host=127.0.0.1,local.port=7001,remote.type=inet,remote.host=127.0.0.1,remote.port=7002 \
    -device virtio-net-pci,netdev=toren &
qemu=$!
trap 'kill $qemu 2>/dev/null || true; cat "$log"; rm -f "$log"' EXIT
tries=0
until grep -q '^driver-vm: carrier 1' "$log"; do
    tries=$((tries + 1))
    if [ $tries -gt 200 ]; then echo "FAIL the guest has no link"; exit 1; fi
    sleep 0.1
done
"$peer" 7002 7001 $mac

#!/bin/sh
# try-usb.sh KERNEL INITRAMFS: like try.sh, but the network card is a USB adapter whose transfers
# are forwarded into the guest (a kernel built with wifi-usb.config). The machine has no PCI bus.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mac=52:54:00:12:34:56
cargo build -q --locked --release --manifest-path "$here/peer/Cargo.toml"
peer=${CARGO_TARGET_DIR:-$here/peer/target}/release/driver-vm-peer
dir=$(mktemp -d)
udp=type=inet,host=127.0.0.1
# The guest has no driver for the ne2k card: it only keeps QEMU's hub between the adapter's cable
# and the small test network going.
qemu-system-x86_64 -M microvm,acpi=off,x-option-roms=off -cpu max -m "${MEM:-64}" \
    -nodefaults -no-user-config -display none -no-reboot \
    -kernel "$1" -initrd "$2" -append "console=ttyS0 quiet" -serial "file:$dir/log" \
    -netdev user,id=world -netdev hubport,id=h1,hubid=0,netdev=world \
    -netdev "dgram,id=cable,local.${udp%,*},local.${udp#*,},local.port=7003,remote.${udp%,*},remote.${udp#*,},remote.port=7004" \
    -netdev hubport,id=h2,hubid=0,netdev=cable \
    -netdev hubport,id=h3,hubid=0 -device ne2k_isa,netdev=h3 \
    -netdev "dgram,id=toren,local.${udp%,*},local.${udp#*,},local.port=7001,remote.${udp%,*},remote.${udp#*,},remote.port=7002" \
    -device virtio-net-device,netdev=toren \
    -chardev "socket,id=usb,path=$dir/usb,server=on,wait=on" \
    -device virtio-serial-device -device virtserialport,chardev=usb,name=usb &
pids=$!
trap 'kill $pids 2>/dev/null || true; cat "$dir/log"; rm -rf "$dir"' EXIT
tries=0
until [ -S "$dir/usb" ]; do
    tries=$((tries + 1))
    if [ $tries -gt 100 ]; then echo "FAIL QEMU does not start"; exit 1; fi
    sleep 0.1
done
python3 "$here/usb-card.py" "$dir/usb" 7004 7003 &
pids="$! $pids"
tries=0
until grep -q '^driver-vm: carrier 1' "$dir/log" 2>/dev/null; do
    tries=$((tries + 1))
    if [ $tries -gt 200 ]; then echo "FAIL the guest has no link"; exit 1; fi
    sleep 0.1
done
"$peer" 7002 7001 $mac

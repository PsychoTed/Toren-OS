#!/bin/sh
# try-package.sh LINUX RAMDISK: starts the graphics guest in plain QEMU, without a card, and waits until its program says that it is ready. So its
# file system opens, and its parts fit together. What it draws only a card shows. `microvm` has the kind of devices that `vm-host` imitates.
set -eu
log=$(mktemp)
qemu-system-x86_64 -M microvm,acpi=off -accel tcg -cpu max -m 512 -nodefaults -display none -no-reboot -kernel "$1" -initrd "$2" \
    -append "console=ttyS0 panic=-1 reboot=t rootfstype=ramfs" -serial "file:$log" \
    -device virtio-serial-device -chardev null,id=toren -device virtserialport,chardev=toren,name=graphics &
qemu=$!
trap 'kill $qemu 2>/dev/null || true; rm -f "$log"' EXIT
tries=0
until grep '^driver-vm: graphics ready' "$log"; do
    tries=$((tries + 1))
    if [ $tries -gt 200 ] || ! kill -0 $qemu 2>/dev/null; then
        tail -30 "$log"
        echo "FAIL the guest is not ready"
        exit 1
    fi
    sleep 0.2
done

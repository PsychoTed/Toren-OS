#!/bin/sh
# try-wifi.sh KERNEL LOGIN: joins an imitated Wi-Fi network in plain QEMU, with WPA3 and WPA2, and
# runs Toren's own network code through it. KERNEL is built with reference.config,
# wifi-usb.config and try-ap.config; LOGIN is the directory build-login.sh wrote.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mac=02:00:00:00:00:00
cargo build -q --locked --release --manifest-path "$here/peer/Cargo.toml"
peer=${CARGO_TARGET_DIR:-$here/peer/target}/release/driver-vm-peer
cargo build -q --locked --release --target x86_64-unknown-linux-musl --manifest-path "$here/try-ap/Cargo.toml"
ap=${CARGO_TARGET_DIR:-$here/try-ap/target}/x86_64-unknown-linux-musl/release/driver-vm-try-ap
dir=$(mktemp -d)
qemu=
trap 'kill $qemu 2>/dev/null || true; cat "$dir/log"; rm -rf "$dir"' EXIT
cp "$ap" "$dir/try-ap"
"$here/build-initramfs.sh" "$dir/initramfs.gz" "$2/wpa_supplicant" "$2/hostapd" "$dir/try-ap"
join() { python3 "$here/wifi-join.py" "$dir/wifi" "$@"; }
for kind in wpa3 wpa2; do
    echo "== $kind"
    rm -f "$dir/wifi"
    qemu-system-x86_64 -M q35 -cpu max -m "${MEM:-96}" -nodefaults -display none -no-reboot \
        -kernel "$1" -initrd "$dir/initramfs.gz" -append "console=ttyS0 quiet rdinit=/try-ap ap=$kind" \
        -serial "file:$dir/log" -netdev user,id=world -device e1000e,netdev=world \
        -netdev dgram,id=toren,local.type=inet,local.host=127.0.0.1,local.port=7001,remote.type=inet,remote.host=127.0.0.1,remote.port=7002 \
        -device virtio-net-pci,netdev=toren \
        -chardev "socket,id=wifi,path=$dir/wifi,server=on,wait=off" \
        -device virtio-serial-pci -device virtserialport,chardev=wifi,name=wifi &
    qemu=$!
    tries=0
    until grep -q 'AP-ENABLED' "$dir/log" 2>/dev/null; do
        tries=$((tries + 1))
        if [ $tries -gt 300 ]; then echo "FAIL no access point"; exit 1; fi
        sleep 0.1
    done
    join toren-test short bad-request
    join no-such-network "correct horse" not-found
    python3 "$here/wifi-join.py" "$dir/wifi" --look toren-test
    # Found only by a guest that calls its name.
    join toren-hidden "correct horse" not-found
    join --hidden toren-hidden "correct horse" joined
    join toren-test "wrong horse" wrong-password
    join toren-test "correct horse" joined
    "$peer" 7002 7001 $mac
    kill $qemu
    wait $qemu || true
done

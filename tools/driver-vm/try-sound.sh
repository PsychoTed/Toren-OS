#!/bin/sh
# try-sound.sh KERNEL INITRAMFS [PERIOD...]: the sound guest in plain QEMU (a kernel built with sound and try-sound), with an
# imitated HD Audio controller on one side and a program that sends a tone on the other. What the controller played is
# recorded and looked at. Every period, in frames of 1/48000 s, is a guest of its own. CARD=ac97: the older kind instead.
# Below 256 frames QEMU's controller itself is too uneven for a buffer of two periods.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
linux=$1 ramdisk=$2
shift 2
[ $# -gt 0 ] || set -- 1024
case ${CARD:-hda} in
    hda) card="-device intel-hda,msi=on -device hda-output,audiodev=ears" ;;
    ac97) card="-device AC97,audiodev=ears" ;;
    *) echo "CARD is hda or ac97" >&2; exit 2 ;;
esac
work=$(mktemp -d)
qemu=
trap 'kill $qemu 2>/dev/null || true; rm -rf "$work"' EXIT
for period in "$@"; do
    # shellcheck disable=SC2086
    qemu-system-x86_64 -M q35 -accel "${ACCEL:-tcg}" -cpu max -m "${MEM:-64}" -nodefaults -display none -no-reboot \
        -kernel "$linux" -initrd "$ramdisk" -append "console=ttyS0 quiet" -serial "file:$work/log" \
        -audiodev "wav,id=ears,path=$work/$period.wav,out.frequency=48000,timer-period=1000" $card \
        -chardev "socket,id=toren,path=$work/toren,server=on,wait=off" -device virtio-serial-pci \
        -device virtserialport,chardev=toren,name=sound &
    qemu=$!
    if ! python3 -I "$here/sound-tone.py" play "$work/toren" "$period" "${SECONDS_OF_TONE:-5}"; then
        cat "$work/log"
        exit 1
    fi
    # The recording gets its length when QEMU ends in an orderly way.
    kill "$qemu"
    wait "$qemu" || true
    grep '^driver-vm:' "$work/log"
    python3 -I "$here/sound-tone.py" listen "$work/$period.wav" "${SECONDS_OF_TONE:-5}"
done

#!/usr/bin/env bash
# Makes a boot disk for the aarch64 kernel: a FAT32 file system with Limine, the kernel and the
# user programs as boot modules (`make run-arm`, tests/aarch64.sh).
#
#   LIMINE_DIR=vendor/limine-12.13.0 tools/arm-image.sh IMAGE KERNEL "BOOT LINE" [MODULE...]
#
# RESOLUTION: the screen mode to ask for; empty takes the one that is there.
# LIMINE_VERBOSE: if set, Limine tells on the screen what it does.

set -eu
[ $# -ge 3 ] || { echo "Usage: $0 IMAGE KERNEL \"BOOT LINE\" [MODULE...]" >&2; exit 2; }
image=$1 kernel=$2 cmdline=$3
shift 3
config=$(mktemp)
trap 'rm -f "$config"' EXIT

{
    [ -z "${LIMINE_VERBOSE:-}" ] || printf 'verbose: yes\n'
    printf 'timeout: 0\n\n/Toren OS\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    randomise_hhdm_base: no\n'
    # Limine finds no usable mode of its own on QEMU's ramfb.
    [ -z "${RESOLUTION=1024x768}" ] || printf '    resolution: %s\n' "$RESOLUTION"
    printf '    cmdline: %s\n' "$cmdline"
    for module; do printf '    module_path: boot():/boot/user/%s\n' "${module##*/}"; done
} > "$config"
rm -f "$image"
mformat -C -i "$image" -T 262144 -h 64 -s 32 -F ::
mmd -i "$image" ::/EFI ::/EFI/BOOT ::/boot ::/boot/limine ::/boot/user
mcopy -i "$image" "${LIMINE_DIR:-vendor/limine-12.13.0}/BOOTAA64.EFI" ::/EFI/BOOT/BOOTAA64.EFI
mcopy -i "$image" "$kernel" ::/boot/kernel
mcopy -i "$image" "$config" ::/boot/limine/limine.conf
[ $# -eq 0 ] || mcopy -i "$image" "$@" ::/boot/user/

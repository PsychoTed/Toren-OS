#!/usr/bin/env bash
# Makes an SD card image for the Raspberry Pi 5 (docs/AARCH64.md, "Raspberry Pi 5").
#
#   make check-arm user-arm
#   UBOOT=u-boot.bin PI_FIRMWARE=DIR LIMINE_DIR=vendor/limine tools/pi5-image.sh IMAGE "BOOT LINE"
#
# LIMINE_DIR holds a BOOTAA64.EFI built from Limine's source with tools/limine-el2-mmu-off.patch
# (docs/AARCH64.md): the released one stops on a Pi 5.
#
# Neither of these two is in the repository, and neither is part of Toren:
#   UBOOT        U-Boot 2026.07 or newer, built from rpi_arm64_defconfig with CONFIG_BOOTDELAY=-2,
#                CONFIG_VIDEO_BPP16=y and CONFIG_PREBOOT="bdinfo; sleep 8". Older ones have no
#                picture on a Pi 5. The delay: noise on a serial port that nothing is connected to
#                must not stop the boot. The rest: text also in 16-bit color, time to photograph it,
#                and no search for PCIe and USB, which nothing here needs.
#   PI_FIRMWARE  bcm2712-rpi-5-b.dtb, bcm2712d0-rpi-5-b.dtb and bcm2712d0.dtbo from
#                github.com/raspberrypi/firmware (boot/ and boot/overlays/).

set -eu
[ $# -eq 2 ] || { echo "Usage: $0 IMAGE \"BOOT LINE\"" >&2; exit 2; }
image=$1 cmdline=$2
: "${UBOOT:?}" "${PI_FIRMWARE:?}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat > "$work/config.txt" <<'EOF'
arm_64bit=1
kernel=u-boot.bin
# The firmware refuses to start what does not say that it is for a Pi 5.
os_check=0
# Turns on the clock of the debug port, which both U-Boot and Toren write to.
enable_uart=1
# A picture also when the monitor is slow to wake up.
hdmi_force_hotplug=1
disable_overscan=1
# The firmware's own choice is 16-bit color whatever U-Boot asks for. Then U-Boot shows its picture
# without text, and Limine and Toren nothing at all.
framebuffer_depth=32
# Toren leaves the fourth byte of a pixel 0, which must not mean transparent.
framebuffer_ignore_alpha=1
# Leave the PCIe link to the RP1 chip up, which has the USB ports behind it: the kernel uses it as
# the firmware set it up.
pciex4_reset=0
EOF

# The same file system as in QEMU, and what the Pi's own firmware reads.
RESOLUTION='' LIMINE_VERBOSE=1 tools/arm-image.sh "$work/fat" kernel/target/aarch64-unknown-none-softfloat/release/kernel "$cmdline" build/arm-user/*
mmd -i "$work/fat" ::/overlays
mcopy -i "$work/fat" "$work/config.txt" "$PI_FIRMWARE/bcm2712-rpi-5-b.dtb" "$PI_FIRMWARE/bcm2712d0-rpi-5-b.dtb" ::/
mcopy -i "$work/fat" "$UBOOT" ::/u-boot.bin
mcopy -i "$work/fat" "$PI_FIRMWARE/bcm2712d0.dtbo" ::/overlays/

# A partition table with that one FAT32 partition, 1 MiB in.
rm -f "$image"
truncate -s $(($(stat -c %s "$work/fat") + 1048576)) "$image"
sectors=$(($(stat -c %s "$work/fat") / 512))
python3 -I - "$image" "$sectors" <<'EOF'
import struct, sys
with open(sys.argv[1], "r+b") as disk:
    disk.seek(446)
    # Active, type 0x0c (FAT32 by sector number); 0xfe 0xff 0xff: no cylinders and heads.
    disk.write(struct.pack("<B3sB3sII", 0x80, b"\xfe\xff\xff", 0x0C, b"\xfe\xff\xff", 2048, int(sys.argv[2])))
    disk.seek(510)
    disk.write(b"\x55\xaa")
EOF
dd if="$work/fat" of="$image" bs=1M seek=1 conv=notrunc,sparse status=none
echo "Done: $image"

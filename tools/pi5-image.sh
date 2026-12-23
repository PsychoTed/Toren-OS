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

# The rest is a partition for the user's files and settings, with a new file system. It is made here
# because Toren never formats a real disk by itself. FILES_MIB is its size.
files_mib=${FILES_MIB:-2048}
fat_bytes=$(stat -c %s "$work/fat")
files_at=$((1048576 + fat_bytes)) files_bytes=$((files_mib * 1048576))
rm -f "$image"
truncate -s $((files_at + files_bytes + 1048576)) "$image"
cargo run --quiet --locked --release --manifest-path user/Cargo.toml -p tfs-server -- "$image" "$files_at" "$files_bytes"
dd if="$work/fat" of="$image" bs=1M seek=1 conv=notrunc,sparse status=none

# GPT, which Toren wants for its partition, and in the old table the FAT partition too: what
# the Pi's firmware and Windows look at. The card is larger than the image; Toren takes the table
# as made for a smaller disk.
python3 -I - "$image" "$fat_bytes" "$files_bytes" <<'EOF'
import os, struct, sys, uuid
from zlib import crc32
image, fat, files = sys.argv[1], int(sys.argv[2]) // 512, int(sys.argv[3]) // 512
last = os.path.getsize(image) // 512 - 1
def entry(kind, first, sectors, name):
    return struct.pack("<16s16sQQQ72s", uuid.UUID(kind).bytes_le, uuid.uuid4().bytes_le,
                       first, first + sectors - 1, 0, name.encode("utf-16-le"))
entries = (entry("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", 2048, fat, "Toren boot")
           + entry("74FEEB0D-DC47-4976-8AAB-AE87B2058072", 2048 + fat, files, "Toren TFS")).ljust(128 * 128, b"\0")
disk_id = uuid.uuid4().bytes_le
def header(here, other, table):
    def pack(crc):
        return struct.pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 0x10000, 92, crc, 0, here, other, 34,
                           last - 33, disk_id, table, 128, 128, crc32(entries))
    return pack(crc32(pack(0))).ljust(512, b"\0")
def old(active, kind, first, sectors):
    # 0xfe 0xff 0xff: no cylinders and heads.
    return struct.pack("<B3sB3sII", active, b"\xfe\xff\xff", kind, b"\xfe\xff\xff", first, sectors)
with open(image, "r+b") as disk:
    disk.seek(446)
    disk.write((old(0x80, 0x0C, 2048, fat) + old(0, 0xEE, 1, 2047)).ljust(64, b"\0") + b"\x55\xaa")
    disk.write(header(1, last, 2) + entries)
    disk.seek((last - 32) * 512)
    disk.write(entries + header(last, 1, last - 32))
EOF
echo "Done: $image"

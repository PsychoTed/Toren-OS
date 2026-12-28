#!/bin/sh
# build-release.sh WORK OUT: the guest that a Toren image carries, and what must go with it when it is handed out.
# Into OUT: `driver-vm-linux`, `driver-vm-ramdisk`, `driver-vm-firmware`, the guest for sound (`driver-vm-sound-linux` and
# `driver-vm-sound-ramdisk`), `driver-vm-licenses.txt` and `driver-vm-sources.tar`, which has
# the source of every part with a license that asks for it, and our build scripts. WORK keeps the parts, for the tests.
# Downloads about 300 MB. Run on Ubuntu: the login program is linked with its libnl, OpenSSL and C library, whose
# source comes from Ubuntu in exactly the version installed here.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1" "$2"
work=$(realpath "$1") out=$(realpath "$2")

"$here/fetch-source.sh" "$work/linux"
"$here/build-kernel.sh" "$work/linux" "$work/guest" net wifi-usb pci wifi-pci
"$here/build-login.sh" "$work/login"
"$here/fetch-firmware.sh" "$work/firmware" "$out/driver-vm-firmware"
"$here/build-initramfs.sh" "$work/initramfs.gz" "$work/login/wpa_supplicant" "$work/firmware"
cp "$work/guest/arch/x86/boot/bzImage" "$out/driver-vm-linux"
cp "$work/initramfs.gz" "$out/driver-vm-ramdisk"
"$here/build-kernel.sh" "$work/linux" "$work/sound-guest" sound
GUEST=sound "$here/build-initramfs.sh" "$out/driver-vm-sound-ramdisk"
cp "$work/sound-guest/arch/x86/boot/bzImage" "$out/driver-vm-sound-linux"

sources=$work/sources
rm -rf "$sources"
mkdir -p "$sources/libraries"
ln "$work/linux.tar.gz" "$sources/linux.tar.gz"
ln "$work/login/source.tar.xz" "$sources/wpa_supplicant.tar.xz"
ln "$work/guest/.config" "$sources/linux.config"
ln "$work/sound-guest/.config" "$sources/linux-sound.config"
mkdir "$sources/driver-vm"
(cd "$here" && tar -c --exclude=target .) | tar -x -C "$sources/driver-vm"
# Lists of source packages, apart from this machine's own. apt checks Ubuntu's signature.
apt=$work/apt
mkdir -p "$apt/lists/partial"
# shellcheck disable=SC1091
. /etc/os-release
for suite in "$VERSION_CODENAME" "$VERSION_CODENAME-updates" "$VERSION_CODENAME-security"; do
    echo "deb-src [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu $suite main"
done >"$apt/sources.list"
from_ubuntu() {
    apt-get -q -o "Dir::Etc::SourceList=$apt/sources.list" -o Dir::Etc::SourceParts=/dev/null \
        -o "Dir::State::Lists=$apt/lists" -o "Dir::Cache=$apt" -o APT::Sandbox::User=root "$@"
}
from_ubuntu update
libraries="libnl-3-dev libssl-dev libc6-dev"
for library in $libraries; do
    # shellcheck disable=SC2016
    package=$(dpkg-query --show --showformat='${source:Package}=${source:Version}' "$library")
    (cd "$sources/libraries" && from_ubuntu source --download-only --only-source "$package")
done
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@1767225600 -cf "$out/driver-vm-sources.tar" \
    -C "$sources" --transform='s,^\.,driver-vm-sources,' .

rust=$(rustc --print sysroot)/share/doc/rust
part() {
    printf '\n\n======== %s ========\n\n' "$1"
    shift
    cat "$@"
}
{
    cat "$here/licenses.txt"
    part "Linux" "$work/linux/COPYING" "$work/linux/LICENSES/preferred/GPL-2.0" \
        "$work/linux/LICENSES/exceptions/Linux-syscall-note"
    part "wpa_supplicant" "$work/login/source-wpa_supplicant/README"
    for library in $libraries; do part "$library" "/usr/share/doc/$library/copyright"; done
    part "LGPL 2.1 (libnl and the C library)" /usr/share/common-licenses/LGPL-2.1
    part "Apache 2.0 (OpenSSL)" /usr/share/common-licenses/Apache-2.0
    part "MIT (the Rust standard library, the crate libc and our init programs)" "$rust/licenses/MIT.txt"
    part "MIT (the crate ruzstd)" "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/ruzstd-0.9.1/LICENSE
    firmware=$work/firmware/lib/firmware
    part "Marvell's firmware" "$firmware/mrvl/LICENCE.Marvell"
    part "Realtek's firmware for wired cards" "$firmware/rtl_nic/LICENSE.r8169"
    part "Realtek's firmware for Wi-Fi" "$firmware/rtlwifi/LICENCE.rtlwifi_firmware.txt"
    part "MediaTek's firmware for MT7601U and MT7662" "$firmware/LICENCE.ralink_a_mediatek_company_firmware"
    part "Ralink's firmware" "$firmware/LICENCE.ralink-firmware.txt"
    cpio --quiet --extract --to-stdout LICENCE.iwlwifi_firmware <"$out/driver-vm-firmware" >"$work/intel-license"
    part "Intel's firmware for Wi-Fi" "$work/intel-license"
    cpio --quiet --extract --to-stdout LICENSE.QualcommAtheros_ath10k <"$out/driver-vm-firmware" >"$work/qualcomm-license"
    part "Qualcomm Atheros' firmware for Wi-Fi" "$work/qualcomm-license"
    for license in broadcom_bcm43xx cypress; do
        cpio --quiet --extract --to-stdout "LICENCE.$license" <"$out/driver-vm-firmware" >"$work/$license-license"
    done
    part "Broadcom's firmware for Wi-Fi" "$work/broadcom_bcm43xx-license"
    part "Cypress' firmware for Broadcom's Wi-Fi" "$work/cypress-license"
    part "MediaTek's firmware for MT7610 and MT7921" "$firmware/mediatek/LICENCE.mediatek"
} >"$out/driver-vm-licenses.txt"
(cd "$out" && sha256sum driver-vm-linux driver-vm-ramdisk driver-vm-firmware driver-vm-sound-linux driver-vm-sound-ramdisk driver-vm-licenses.txt driver-vm-sources.tar >SHA256SUMS.txt)
ls -l "$out"

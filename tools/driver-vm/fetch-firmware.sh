#!/bin/sh
# fetch-firmware.sh OUT: the firmware that the guest's cards load, unmodified, with its licenses, into OUT/lib/firmware.
# From Ubuntu's packages of linux-firmware. Everything that the drivers in wifi-usb.config and pci.config ask for and
# that Ubuntu has: Atheros' files for ath9k_htc are in no package. Of what wifi-pci.config asks for, Intel's 7265 and what
# the USB adapters have too: all of it would not fit into the guest's memory.
set -eu
version=20260319.git217ca6e4
mkdir -p "$1"
out=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$out/lib"

# fetch MAKER REVISION SHA256: the package of that maker's firmware, unpacked in $work/files.
fetch() {
    package=linux-firmware-$1
    curl --fail --silent --show-error --location --output "$work/package.deb" \
        "http://archive.ubuntu.com/ubuntu/pool/main/l/$package/${package}_$version-0ubuntu$2_all.deb"
    echo "$3  $work/package.deb" | sha256sum --check
    rm -rf "$work/files"
    dpkg-deb --extract "$work/package.deb" "$work/files"
}
# take DIRECTORY FILE...: the files, where Linux looks for them.
take() {
    mkdir -p "$out/lib/firmware/$1"
    directory=$1
    shift
    for file in "$@"; do
        # Through a pipe, because some are links.
        zstd --quiet --decompress <"$work/files/usr/lib/firmware/$directory/$file.zst" >"$out/lib/firmware/$directory/$file"
    done
}
# license NAME DIRECTORY: the terms want it next to the files, wherever they go.
license() {
    gzip -dc "$work/files/usr/share/doc/$package/licenses/$1.gz" >"$out/lib/firmware/$2/$1"
}

# The Surface Pro 2's Wi-Fi (88W8797).
fetch marvell-wireless 1 d2c8aa87c981bd09f1bab833fe52a47c8eda079d51939cd9ac2771e5ad104c88
take mrvl usb8797_uapsta.bin
license LICENCE.Marvell mrvl

# Wired cards on PCI and USB (r8169, r8152), and Wi-Fi on USB (rtl8xxxu, rtw88).
fetch realtek 1 bf1467efbb459ecb81cd2bd66b1a484fceaa8ca9539e5c440ab27e3d993665a7
take rtl_nic rtl8105e-1.fw rtl8106e-1.fw rtl8106e-2.fw rtl8107e-2.fw rtl8125a-3.fw rtl8125b-2.fw rtl8125bp-2.fw \
    rtl8125d-1.fw rtl8125d-2.fw rtl8126a-2.fw rtl8126a-3.fw rtl8127a-1.fw rtl8153a-2.fw rtl8153a-3.fw rtl8153a-4.fw \
    rtl8153b-2.fw rtl8153c-1.fw rtl8156a-2.fw rtl8156b-2.fw rtl8168d-1.fw rtl8168d-2.fw rtl8168e-1.fw rtl8168e-2.fw \
    rtl8168e-3.fw rtl8168f-1.fw rtl8168f-2.fw rtl8168fp-3.fw rtl8168g-2.fw rtl8168g-3.fw rtl8168h-2.fw rtl8402-1.fw \
    rtl8411-1.fw rtl8411-2.fw
license LICENSE.r8169 rtl_nic
take rtlwifi rtl8188eufw.bin rtl8188fufw.bin rtl8192cufw_A.bin rtl8192cufw_B.bin rtl8192cufw_TMSC.bin rtl8192eu_nic.bin \
    rtl8192fufw.bin rtl8710bufw_SMIC.bin rtl8710bufw_UMC.bin rtl8723aufw_A.bin rtl8723aufw_B.bin rtl8723aufw_B_NoBT.bin \
    rtl8723bu_nic.bin
license LICENCE.rtlwifi_firmware.txt rtlwifi
take rtw88 rtw8723d_fw.bin rtw8812a_fw.bin rtw8814a_fw.bin rtw8821a_fw.bin rtw8821c_fw.bin rtw8822b_fw.bin rtw8822c_fw.bin
license LICENCE.rtlwifi_firmware.txt rtw88

# Wi-Fi on USB (rt2800usb, mt7601u, mt76x0u, mt76x2u, mt7921u).
fetch mediatek 1 a6286360f1293e8fe9f16c9fe2b4e01dfd83bec748e55ff738f69ad5d94f2d41
take . mt7601u.bin mt7662.bin mt7662_rom_patch.bin
license LICENCE.ralink_a_mediatek_company_firmware .
take . rt2870.bin
license LICENCE.ralink-firmware.txt .
take mediatek mt7610u.bin WIFI_RAM_CODE_MT7961_1.bin WIFI_MT7961_patch_mcu_1_2_hdr.bin
license LICENCE.mediatek mediatek

# Built-in Wi-Fi (iwlwifi): both kinds of the 7265.
fetch intel-wireless 2 2e16bc6160fd97c065eeedc7bcfbfc38f16eff66655260e5c2ae3b86ff614e35
take . iwlwifi-7265-17.ucode iwlwifi-7265D-29.ucode
license LICENCE.iwlwifi_firmware .

du -sh "$out/lib/firmware"

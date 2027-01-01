#!/bin/sh
# fetch-firmware.sh OUT ARCHIVE: the firmware that the guest's cards load, unmodified, with its licenses. Into OUT/lib/firmware
# what goes into the RAM disk, and into ARCHIVE what Toren hands over when Linux asks for it (user/vm-host/src/firmware.rs).
# From Ubuntu's packages of linux-firmware. Everything that the drivers in wifi-usb.config and pci.config ask for and
# that Ubuntu has: Atheros' files for ath9k_htc are in no package. What only the drivers in wifi-pci.config ask for is in the
# archive: all of it would not fit into the guest's memory.
set -eu
version=20260319.git217ca6e4
mkdir -p "$1"
out=$(realpath "$1") archive=$(realpath "$2")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$out/lib"
mkdir "$work/later"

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
# later DIRECTORY FILE...: the same for the archive, where they stay as Ubuntu packs them.
later() {
    mkdir -p "$work/later/$1"
    directory=$1
    shift
    for file in "$@"; do
        zstd --quiet --test <"$work/files/usr/lib/firmware/$directory/$file.zst"
        cp -L "$work/files/usr/lib/firmware/$directory/$file.zst" "$work/later/$directory/$file.zst"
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
# MT7922, built in.
later mediatek WIFI_RAM_CODE_MT7922_1.bin WIFI_MT7922_patch_mcu_1_1_hdr.bin
cp "$out/lib/firmware/mediatek/LICENCE.mediatek" "$work/later/"

# Built-in Wi-Fi (iwlwifi): of every card the newest file that the driver takes. From the 1000 to the BE200.
fetch intel-wireless 2 2e16bc6160fd97c065eeedc7bcfbfc38f16eff66655260e5c2ae3b86ff614e35
later . iwlwifi-100-5.ucode iwlwifi-105-6.ucode iwlwifi-135-6.ucode iwlwifi-1000-5.ucode iwlwifi-2000-6.ucode \
    iwlwifi-2030-6.ucode iwlwifi-3160-17.ucode iwlwifi-3168-29.ucode iwlwifi-5000-5.ucode iwlwifi-5150-2.ucode \
    iwlwifi-6000-4.ucode iwlwifi-6000g2a-6.ucode iwlwifi-6000g2b-6.ucode iwlwifi-6050-5.ucode iwlwifi-7260-17.ucode \
    iwlwifi-7265-17.ucode iwlwifi-7265D-29.ucode iwlwifi-8000C-36.ucode iwlwifi-8265-36.ucode \
    iwlwifi-9000-pu-b0-jf-b0-46.ucode iwlwifi-9260-th-b0-jf-b0-46.ucode \
    iwlwifi-Qu-b0-hr-b0-77.ucode iwlwifi-Qu-b0-jf-b0-77.ucode iwlwifi-Qu-c0-hr-b0-77.ucode iwlwifi-Qu-c0-jf-b0-77.ucode \
    iwlwifi-QuZ-a0-hr-b0-77.ucode iwlwifi-QuZ-a0-jf-b0-77.ucode iwlwifi-cc-a0-77.ucode \
    iwlwifi-so-a0-gf-a0-89.ucode iwlwifi-so-a0-gf-a0.pnvm iwlwifi-so-a0-hr-b0-89.ucode iwlwifi-so-a0-jf-b0-77.ucode \
    iwlwifi-ty-a0-gf-a0-89.ucode iwlwifi-ty-a0-gf-a0.pnvm \
    iwlwifi-ma-b0-gf-a0-89.ucode iwlwifi-ma-b0-gf-a0.pnvm iwlwifi-ma-b0-gf4-a0-89.ucode iwlwifi-ma-b0-gf4-a0.pnvm \
    iwlwifi-ma-b0-hr-b0-89.ucode iwlwifi-gl-c0-fm-c0-98.ucode iwlwifi-gl-c0-fm-c0.pnvm iwlwifi-sc-a0-gf-a0-100.ucode
gzip -dc "$work/files/usr/share/doc/$package/licenses/LICENCE.iwlwifi_firmware.gz" >"$work/later/LICENCE.iwlwifi_firmware"

# Built-in Wi-Fi (ath10k): of every card the newest file that the driver takes, and what it knows of each maker's board. ath9k needs none.
fetch qualcomm-wireless 1 b5a8994734a9cda82008cb7b449aa2aab4eafa62e6813e24655b07eee6f41b7f
later ath10k/QCA6174/hw2.1 board.bin board-2.bin firmware-5.bin
later ath10k/QCA6174/hw3.0 board.bin board-2.bin firmware-6.bin
later ath10k/QCA9377/hw1.0 board.bin board-2.bin firmware-6.bin
later ath10k/QCA9887/hw1.0 board.bin firmware-5.bin
later ath10k/QCA9888/hw2.0 board-2.bin firmware-5.bin
later ath10k/QCA988X/hw2.0 board.bin firmware-5.bin
later ath10k/QCA99X0/hw2.0 board-2.bin firmware-5.bin
later ath10k/QCA9984/hw1.0 board-2.bin firmware-5.bin
{
    gzip -dc "$work/files/usr/share/doc/$package/licenses/LICENSE.QualcommAtheros_ath10k.gz"
    # What Qualcomm wants said about others' code in these files. Some cards share one notice.
    for notice in QCA6174/hw2.1/notice_ath10k_firmware-5 QCA6174/hw3.0/notice_ath10k_firmware-6 QCA9887/hw1.0/notice_ath10k_firmware-5 \
        QCA99X0/hw2.0/notice_ath10k_firmware-5 QCA4019/hw1.0/notice_ath10k_firmware-5; do
        printf '\n==== %s ====\n\n' "$notice"
        zstd --quiet --decompress <"$work/files/usr/lib/firmware/ath10k/$notice.txt.zst"
    done
} >"$work/later/LICENSE.QualcommAtheros_ath10k"

# Built-in Wi-Fi (brcmfmac): every card on PCI that Ubuntu has firmware for. What the kernel lends is the same list (`devices/rules.txt`).
fetch broadcom-wireless 1 6f5eb35901d57a2996d8b3407ff79048f44d627c9456a832a2d0954156a72694
later brcm brcmfmac4350-pcie.bin brcmfmac4350c2-pcie.bin brcmfmac4356-pcie.bin brcmfmac4356-pcie.clm_blob brcmfmac43570-pcie.bin \
    brcmfmac43570-pcie.clm_blob brcmfmac4358-pcie.bin brcmfmac43602-pcie.bin brcmfmac4366b-pcie.bin brcmfmac4366c-pcie.bin \
    brcmfmac4371-pcie.bin brcmfmac54591-pcie.bin brcmfmac54591-pcie.clm_blob
for name in LICENCE.broadcom_bcm43xx LICENCE.cypress; do
    gzip -dc "$work/files/usr/share/doc/$package/licenses/$name.gz" >"$work/later/$name"
done

"$(dirname "$0")/pack-firmware.sh" "$work/later" "$archive"
du -sh "$out/lib/firmware" "$archive"

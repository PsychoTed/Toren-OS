#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# release-files.sh VERSION DIR: what a release of build/toren-x86_64.iso consists of, into the new directory DIR: the
# ISO, the source of the Linux in it (GPL), the licenses, SHA256SUMS.txt, and notes.md, the text of the release.
set -euo pipefail
cd "$(dirname "$0")/.."
version=${1:?usage: release-files.sh VERSION DIR}
out=${2:?usage: release-files.sh VERSION DIR}
root=build/iso_root
iso=toren-os-$version-x86_64.iso

if [ -e "$root/boot/user/linux-apps.bundle" ]; then
    echo "release-files.sh: the ISO has Linux apps, and their source is not collected (THIRD_PARTY_NOTICES.md): make iso LINUX_APPS=" >&2
    exit 1
fi
mkdir "$out"
cp build/toren-x86_64.iso "$out/$iso"
cp "$root/licenses/toren.txt" "$out/licenses.txt"
cp "$root/licenses/driver-vm.txt" "$out/driver-vm-licenses.txt"

# The guest and its source were published together, with sums. Those of the guest have to be the ones that image.txt names.
guest=$(sed -n 's/^release //p' tools/driver-vm/image.txt)
from=${GUEST_RELEASE_URL:-https://github.com/PsychoTed/Toren-OS/releases/download/$guest}
sums=$(curl --fail --silent --show-error --location --retry 3 "$from/SHA256SUMS.txt")
grep -v '^#\|^release ' tools/driver-vm/image.txt | while read -r line; do
    grep -qxF "$line" <<<"$sums" || { echo "release-files.sh: $guest does not have the guest of image.txt: $line" >&2; exit 1; }
done
curl --fail --silent --show-error --location --retry 3 --output "$out/driver-vm-sources.tar" "$from/driver-vm-sources.tar"
grep ' driver-vm-sources.tar$' <<<"$sums" | (cd "$out" && sha256sum --check --strict --quiet)

for file in "$out"/*; do
    # GitHub takes files under 2 GiB.
    [ "$(stat -c %s "$file")" -lt $((2 << 30)) ] || { echo "release-files.sh: $file is too big for a release" >&2; exit 1; }
done
# With image.txt's commit, not main: the text has to be right in a year too.
commit=$(git rev-parse HEAD)
docs=https://github.com/PsychoTed/Toren-OS/blob/$commit
{
    tools/release-check.sh --summary "$version"
    cat <<END

## Files

- \`$iso\`: Toren OS for a PC with UEFI. Write it to a USB stick (Rufus: DD image mode) and start the computer from it. It can be tried
  without changing the computer. "Install Toren OS" in its menu **erases the disk that you choose**.
- \`SHA256SUMS.txt\`: check the download with \`sha256sum --check --ignore-missing SHA256SUMS.txt\`.
- \`licenses.txt\` and \`driver-vm-licenses.txt\`: the licenses, which are on the ISO too.
- \`driver-vm-sources.tar\`: the source of the Linux that Toren runs its Wi-Fi, network cards and sound with ($guest).

Toren is an early prototype: do not trust it with your only copy of anything. The computer's Secure Boot has to be off.
Wine, for Windows programs, is not on the ISO: install it from the app library, which needs a network.

[How to install](${docs}/docs/INSTALLER.md) · [All changes](${docs}/CHANGELOG.md) · Built from commit ${commit:0:12}.
END
} >"$out/notes.md"
sums=$(cd "$out" && sha256sum -- * | grep -v ' notes.md$')
echo "$sums" >"$out/SHA256SUMS.txt"
ls -l "$out"

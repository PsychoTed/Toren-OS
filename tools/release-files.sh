#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# release-files.sh VERSION DIR: what a release of build/toren-x86_64.iso consists of, into the new directory DIR: the
# ISO, the source of the Linux in it (GPL), the licenses, SHA256SUMS.txt, and notes.md, the text of the release.
#
# If the ISO has Wine, its source has to be in the release too. That takes gigabytes, so it is a step of its own:
# this one writes build/linux-apps-manifests, and tools/app-bundle/sources.py makes the source from that.
set -euo pipefail
# Also inside $(...), where source_of below runs.
shopt -s inherit_errexit
cd "$(dirname "$0")/.."
version=${1:?usage: release-files.sh VERSION DIR}
out=${2:?usage: release-files.sh VERSION DIR}
root=build/iso_root
iso=toren-os-$version-x86_64.iso

manifests=build/linux-apps-manifests
rm -rf "$manifests"
mkdir "$out"
if [ -e "$root/boot/user/linux-apps.bundle" ]; then
    mkdir "$manifests"
    cargo run --quiet --locked --release --manifest-path tools/app-bundle/Cargo.toml -- --manifests "$root/boot/user/linux-apps.bundle" "$manifests"
    cp "$root/licenses/linux-apps.txt" "$out/linux-apps-licenses.txt"
    wine="Wine, for Windows programs, comes with it: \"Install Toren OS\" puts it on the disk."
    wine_files="
- \`linux-apps-sources-*.tar\`: the source of Wine and what it needs. \`linux-apps-sources.txt\` says what is in them."
else
    wine="Wine, for Windows programs, is not on the ISO: install it from the app library, which needs a network."
    wine_files=
fi
cp build/toren-x86_64.iso "$out/$iso"
cp "$root/licenses/toren.txt" "$out/licenses.txt"
cp "$root/licenses/driver-vm.txt" "$out/driver-vm-licenses.txt"

cp "$root/licenses/x11.txt" "$out/x11-licenses.txt"

# source_of PIN FILE [URL]: programs and their source were published together, with sums. Those of the programs have to be the ones
# that PIN names. Prints the name of that release.
source_of() {
    local release from sums
    release=$(sed -n 's/^release //p' "$1")
    from=${3:-https://github.com/PsychoTed/Toren-OS/releases/download/$release}
    sums=$(curl --fail --silent --show-error --location --retry 3 --retry-all-errors "$from/SHA256SUMS.txt")
    grep -v '^#\|^release ' "$1" | while read -r line; do
        grep -qxF "$line" <<<"$sums" || { echo "release-files.sh: $release does not have what $1 names: $line" >&2; exit 1; }
    done
    curl --fail --silent --show-error --location --retry 3 --retry-all-errors --output "$out/$2" "$from/$2"
    grep " $2\$" <<<"$sums" | (cd "$out" && sha256sum --check --strict --quiet)
    echo "$release"
}
guest=$(source_of tools/driver-vm/image.txt driver-vm-sources.tar "${GUEST_RELEASE_URL:-}")
x_server=$(source_of tools/x11/image.txt x11-sources.tar "${X11_RELEASE_URL:-}")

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
  without changing the computer. "Install Toren OS" in its menu, under "Install or update", **erases the disk**, or uses the free space beside another system: you choose.
  "Set up Toren OS on this stick" makes the stick keep apps, files and settings, and leaves the computer's own disks alone.
- \`SHA256SUMS.txt\`: check the download with \`sha256sum --check --ignore-missing SHA256SUMS.txt\`.
- \`*licenses.txt\`: the licenses, which are on the ISO too.
- \`driver-vm-sources.tar\`: the source of the Linux that Toren runs its Wi-Fi, network cards and sound with ($guest).
- \`x11-sources.tar\`: the source of the X server that Steam's windows need ($x_server).$wine_files

Toren is an early prototype: do not trust it with your only copy of anything. The computer's Secure Boot has to be off.
$wine

[How to install](${docs}/docs/INSTALLER.md) · [All changes](${docs}/CHANGELOG.md) · Built from commit ${commit:0:12}.
END
} >"$out/notes.md"
sums=$(cd "$out" && sha256sum -- * | grep -v ' notes.md$')
echo "$sums" >"$out/SHA256SUMS.txt"
ls -l "$out"

#!/bin/sh
# fetch-guest.sh DIR [PIN]: the published guest that goes into an image (image.txt, checked), into DIR. With PIN what that file names, in
# the same form (tools/x11/image.txt). Does nothing when it is there already. From this repository's releases, where
# .github/workflows/driver-vm.yml and x11.yml put them.
set -eu
pin=$(realpath "${2:-$(dirname "$0")/image.txt}")
release=$(sed -n 's/^release //p' "$pin")
sums=$(grep -v '^#\|^release ' "$pin")
mkdir -p "$1"
cd "$1"
if echo "$sums" | sha256sum --check --status 2>/dev/null; then exit 0; fi
echo "Fetching $release"
for file in $(echo "$sums" | awk '{ print $2 }'); do
    curl --fail --silent --show-error --location --retry 3 --retry-all-errors --output "$file.new" \
        "https://github.com/PsychoTed/Toren-OS/releases/download/$release/$file" || {
        echo "fetch-guest.sh: no $file. To build Toren without the driver VM (no Wi-Fi): make DRIVER_VM=, and without X11 windows: make X11=" >&2
        exit 1
    }
    mv "$file.new" "$file"
done
if ! echo "$sums" | sha256sum --check --quiet; then
    rm -f $(echo "$sums" | awk '{ print $2 }')
    echo "fetch-guest.sh: what came is not what $pin names" >&2
    exit 1
fi

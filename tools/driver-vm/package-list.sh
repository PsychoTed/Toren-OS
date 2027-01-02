#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# The boot module `driver-packages` from `packages/*.txt`: for each package its name, the kind of its guest and its files, and then the
# drivers and devices of that guest's list. user/toren-drivers reads it.
set -eu
here=$(dirname "$0")
for package; do
    name=$(sed -n 's/^release //p' "$package")
    guest=$(sed -n 's/^devices //p' "$package")
    [ -n "$name" ] && [ -f "$here/devices/$guest.txt" ] || { echo "$package: no name or no list of devices" >&2; exit 1; }
    echo "package $name $guest"
    grep '^file ' "$package"
    grep -v '^guest \|^#' "$here/devices/$guest.txt"
done

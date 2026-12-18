#!/usr/bin/env bash
# Run acpi-server's scan over the public linuxhw/ACPI collection of acpidump outputs
# (https://github.com/linuxhw/ACPI, CC BY 4.0) and print the totals (ADR-0035).
#
#   tools/acpi-corpus.sh [CATEGORY...]   default: Notebook Convertible Tablet
#   ACPI_VERBOSE=1 tools/acpi-corpus.sh  also list every I2C HID device and failure
#
# The dumps are downloaded to build/acpi-corpus (sparse, only the .bin files of the chosen
# categories) and never committed: some contain serial numbers and product keys.
set -euo pipefail
cd "$(dirname "$0")/.."
DIR=build/acpi-corpus
categories=("$@")
[ $# -eq 0 ] && categories=(Notebook Convertible Tablet)

if [ ! -d "$DIR/.git" ]; then
    git clone -q --depth 1 --filter=blob:none --no-checkout https://github.com/linuxhw/ACPI.git "$DIR"
fi
pattern=$(printf '%s|' "${categories[@]}")
git -C "$DIR" ls-tree -r --name-only HEAD | grep -E "^(${pattern%|})/.*\.bin$" > "$DIR.list"
tr '\n' '\0' < "$DIR.list" | xargs -0 git -C "$DIR" checkout -q HEAD --

# Unwinding so that an interpreter panic counts as one failed dump instead of ending the run.
CARGO_PROFILE_RELEASE_PANIC=unwind cargo build -q --release --manifest-path user/Cargo.toml \
    -p acpi-server --target-dir build/acpi-corpus-host
(cd "$DIR" && tr '\n' '\0' < "../acpi-corpus.list" | xargs -0 ../acpi-corpus-host/release/acpi-server)

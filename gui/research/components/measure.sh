#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(realpath -m "${CARGO_TARGET_DIR:-target}")"
binary="$CARGO_TARGET_DIR/release/toren-gui-component-spike"
output=$(realpath -m "${1:-target/golden.ppm}")
mkdir -p "$(dirname "$output")"
printf 'variant elf_bytes timing\n'
for variant in baseline raster text layout accessibility all; do
    args=()
    case "$variant" in
        baseline) ;;
        all) args=(--all-features) ;;
        *) args=(--features "$variant") ;;
    esac
    cargo build --locked --release "${args[@]}"
    printf '%s %s ' "$variant" "$(stat -c %s "$binary")"
    if [[ "$variant" == all ]]; then
        "$binary" "$output"
    else
        "$binary"
    fi
    printf "%s page " "$variant"
    "$binary" --page
done

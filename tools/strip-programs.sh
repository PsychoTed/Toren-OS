#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copy programs without what no running Toren reads (symbol names, debug data), and keep that beside
# them, so that an address in a crash log can still be traced (docs/TESTING.md, "Crash logs").
#
#   strip-programs.sh <folder for the programs> <folder for the symbols> <program>...
#
# The symbols of `weather` become `weather.debug`. The tool comes with Rust.
set -euo pipefail

[ $# -ge 3 ] || { sed -n '3,9s/^# \{0,1\}//p' "$0" >&2; exit 2; }
out=$1 symbols=$2
shift 2

host=$(rustc -vV | sed -n 's/^host: //p')
rust=$(rustc --print sysroot)
objcopy=$rust/lib/rustlib/$host/bin/rust-objcopy
[ -x "$objcopy" ] || { echo "strip-programs: $objcopy is missing" >&2; exit 1; }

# Its LLVM library lies where rustc has it, and rustc sets this path for it too.
export LD_LIBRARY_PATH="$rust/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

mkdir -p "$out" "$symbols"
for program; do
    name=${program##*/}
    "$objcopy" --only-keep-debug "$program" "$symbols/$name.debug"
    "$objcopy" --strip-all "$program" "$out/$name"
done

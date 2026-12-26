#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# The changes of the kernel's ABI (kernel/abi.d/README.md).
#
#   tools/abi.sh list          the number that each change got, in the order they came to this branch
#   tools/abi.sh check [BASE]  checks the files, and that none that BASE has is gone or renamed

set -euo pipefail
cd "$(dirname "$0")/.."

DIR=kernel/abi.d
FIRST=$(sed -n 's/^const ABI_MINOR_BASE: usize = \([0-9]*\);$/\1/p' kernel/build.rs)
[ -n "$FIRST" ] || { echo "kernel/build.rs: no ABI_MINOR_BASE" >&2; exit 1; }

list() {
    git log --first-parent --diff-merges=first-parent --no-renames --reverse --diff-filter=A \
        --format= --name-only -- "$DIR/*.md" |
        awk -v n="$FIRST" -v readme="$DIR/README.md" \
            '$0 != "" && $0 != readme && !seen[$0]++ { sub(/.*\//, ""); sub(/\.md$/, ""); print "0." ++n, $0 }'
}

check() {
    local f bad=0 n=0 gone
    for f in "$DIR"/*; do
        [ "$f" != "$DIR/README.md" ] || continue
        [ -e "$f" ] || continue
        n=$((n + 1))
        if ! [[ "${f##*/}" =~ ^[a-z0-9][a-z0-9-]*\.md$ ]]; then
            echo "$f: the file name must be lower case letters, digits and hyphens, and end with .md" >&2
            bad=1
        fi
        if ! grep -q '[^[:space:]]' "$f"; then
            echo "$f: say what changed" >&2
            bad=1
        fi
    done
    if [ -n "${1:-}" ]; then
        gone=$(git diff --name-only --no-renames --diff-filter=D "$1" HEAD -- "$DIR")
        if [ -n "$gone" ]; then
            echo "$gone: never removed or renamed, or an ABI number changes its meaning ($DIR/README.md)" >&2
            bad=1
        fi
    fi
    [ "$bad" -eq 0 ] || exit 1
    echo "$DIR: $n changes, ABI 0.$((FIRST + n))"
}

case "${1:-}" in
    list) list ;;
    check) check "${2:-}" ;;
    *) echo "usage: tools/abi.sh list | check [BASE]" >&2; exit 2 ;;
esac

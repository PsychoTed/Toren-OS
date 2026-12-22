#!/usr/bin/env bash
# Reads changed file names (one per line) on stdin and prints `true` if all of
# them are documentation that no build or QEMU case reads, otherwise `false`.
# CI then skips the QEMU cases (.github/workflows/test.yml). No files: `false`.
set -eu
count=0
while IFS= read -r file; do
    [ -n "$file" ] || continue
    count=$((count + 1))
    case "$file" in
        docs/*.md|changelog.d/*.md) ;;
        */*) echo false; exit 0 ;;
        *.md) ;;
        *) echo false; exit 0 ;;
    esac
done
[ "$count" -gt 0 ] && echo true || echo false

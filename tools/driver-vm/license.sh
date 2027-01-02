#!/bin/sh
# license.sh FILES NAME: prints the license NAME of linux-firmware, from one of Ubuntu's packages that is unpacked in FILES. Its terms want it
# next to the files. Until the summer of 2026 each license was a file of its own. Now all are in the package's `copyright`, in Debian's form
# (DEP-5): a space before each line, and a point for an empty one.
set -eu
old=$(find "$1/usr/share/doc" -path "*/licenses/$2.gz")
if [ -n "$old" ]; then
    exec gzip -dc "$old"
fi
name=${2#LICEN[CS]E.}
text=$(awk -v start="License: Redistributable-${name%.txt}" '
    # The same line also ends the paragraph that says which files have the license, and there nothing follows it.
    $0 == start { inside = 1; next }
    !/^ / { inside = 0 }
    inside { sub(/^ /, ""); if ($0 == ".") $0 = ""; print }' "$1"/usr/share/doc/linux-firmware-*/copyright)
[ -n "$text" ] || { echo "license.sh: $1 has no license $2" >&2; exit 1; }
printf '%s\n' "$text"

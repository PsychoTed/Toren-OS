#!/bin/sh
# apply-change.sh PATCH FILE...: applies a change that driver-update.yml's other jobs made, if all that it does is to change the content of the files
# named. Run at the top of a clean checkout. It asks git what has changed instead of reading the patch, which can hide a renamed file.
set -eu
patch=$1
shift
# What was built can be the same as before.
[ -s "$patch" ] || exit 0
before=$(git write-tree)
git apply --index "$patch"
# Not through a pipe, which would hide that git failed.
changed=$(git diff-index --cached --raw --no-renames "$before")
[ -n "$changed" ] || { echo "apply-change.sh: not allowed: a patch that changes nothing" >&2; exit 1; }
while IFS="$(printf '\t')" read -r what path; do
    allowed=
    for file in "$@"; do [ "$path" = "$file" ] && allowed=yes; done
    # Both modes, so that no file becomes a link or a program.
    case $what in
        ":100644 100644 "*" M" | ":100755 100755 "*" M") ;;
        *) allowed= ;;
    esac
    [ -n "$allowed" ] || { echo "apply-change.sh: not allowed: $what $path" >&2; exit 1; }
done <<END
$changed
END

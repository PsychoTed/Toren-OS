#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Changelog fragments (changelog.d/). Each PR puts its entry in its own file
# instead of editing "Unreleased" in CHANGELOG.md, so parallel PRs don't
# conflict. At a release the fragments are collected into CHANGELOG.md and
# removed. Format and rules: changelog.d/README.md.
#
#   tools/changelog.sh check               checks the fragments' format
#   tools/changelog.sh preview             shows "Unreleased" as it would look
#   tools/changelog.sh release VER [DATE]  collects the fragments under ## [VER]
#                                          and removes them (git rm)
#
# Order: newest first, by the commit that added the fragment (git log).
# Fragments not yet committed count as newest; ties are sorted by file name.
# Only bash, coreutils, awk and git.

set -euo pipefail
cd "$(dirname "$0")/.."

DIR=changelog.d
LOG=CHANGELOG.md

fragments() {
    local f
    for f in "$DIR"/*.md; do
        [ -e "$f" ] || continue
        [ "$(basename "$f")" = README.md ] && continue
        printf '%s\n' "$f"
    done
}

# Fragments sorted newest first.
sorted() {
    local f t
    fragments | while IFS= read -r f; do
        t=$(git log --diff-filter=A --format=%ct -1 -- "$f" 2>/dev/null || true)
        [ -n "$t" ] || t=9999999999   # not committed: newest
        printf '%s\t%s\n' "$t" "$f"
    done | sort -t "$(printf '\t')" -k1,1nr -k2,2 | cut -f2
}

check() {
    local f name first bad=0 n=0
    while IFS= read -r f; do
        n=$((n + 1))
        name=$(basename "$f")
        if ! [[ "$name" =~ ^[a-z0-9][a-z0-9.-]*\.md$ ]]; then
            echo "$f: the file name must be lower case letters, digits, dots and hyphens (e.g. tfs-step6-fuzz.md)" >&2
            bad=1
        fi
        first=$(head -n 1 "$f")
        if ! [[ "$first" =~ ^###\ [^[:space:]] ]]; then
            echo "$f: the first line must be a heading '### ...'" >&2
            bad=1
        fi
        if grep -qE '^#{1,2} ' "$f"; then
            echo "$f: level 1-2 headings ('#', '##') belong in CHANGELOG.md, not in a fragment" >&2
            bad=1
        fi
        if [ "$(grep -cvE '^[[:space:]]*$' "$f")" -lt 2 ]; then
            echo "$f: the fragment needs at least one line below the heading" >&2
            bad=1
        fi
        if [ -n "$(tail -c 1 "$f")" ]; then
            echo "$f: the last line has no line ending" >&2
            bad=1
        fi
        if grep -q $'\r' "$f"; then
            echo "$f: CRLF line endings, use LF" >&2
            bad=1
        fi
    done < <(fragments)
    [ "$bad" -eq 0 ] || exit 1
    echo "changelog.d: $n fragments, format ok"
}

# The fragments newest first, with an empty line after each.
collect() {
    local f
    while IFS= read -r f; do
        # Strip trailing empty lines from the fragment.
        awk '{ l[NR] = $0 } END { n = NR; while (n > 0 && l[n] ~ /^[[:space:]]*$/) n--; for (i = 1; i <= n; i++) print l[i] }' "$f"
        echo
    done < <(sorted)
}

preview() {
    echo "## [Unreleased]"
    echo
    collect
    # What is already under "Unreleased" in CHANGELOG.md (from before fragments).
    awk '/^## \[Unreleased\]/ { on = 1; next } on && /^## \[/ { exit } on' "$LOG" | sed '/./,$!d'
}

release() {
    local ver=${1:?give a version, e.g. tools/changelog.sh release 0.4}
    local date=${2:-$(date +%F)}
    local tmp files
    if grep -qF "## [$ver]" "$LOG"; then
        echo "$LOG already has a section ## [$ver]" >&2
        exit 1
    fi
    grep -q '^## \[Unreleased\]' "$LOG" || { echo "$LOG has no ## [Unreleased]" >&2; exit 1; }
    check >/dev/null
    tmp=$(mktemp)
    collect > "$tmp"
    # A new empty "Unreleased", then the version with the fragments followed by
    # what was already under "Unreleased".
    awk -v ver="$ver" -v date="$date" -v frag="$tmp" '
        /^## \[Unreleased\]/ && !done {
            print; print ""
            print "## [" ver "] – " date; print ""
            while ((getline line < frag) > 0) print line
            done = 1; skip = 1; next
        }
        skip && /^[[:space:]]*$/ { next }
        { skip = 0; print }
    ' "$LOG" > "$LOG.tmp"
    mv "$LOG.tmp" "$LOG"
    rm -f "$tmp"
    files=$(fragments)
    if [ -n "$files" ]; then
        # shellcheck disable=SC2086
        git rm -q --cached --ignore-unmatch $files
        # shellcheck disable=SC2086
        rm -f $files
    fi
    git add "$LOG"
    echo "Done: ## [$ver] – $date in $LOG. Write a summary under the heading and review before committing."
}

case "${1:-}" in
    check) check ;;
    preview) preview ;;
    release) shift; release "$@" ;;
    *) sed -n '9,12p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac

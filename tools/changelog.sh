#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Ändringsloggens fragment (changelog.d/). Varje PR lägger sin post i en egen
# fil i stället för att redigera "Unreleased" i CHANGELOG.md, så att parallella
# PR:er inte krockar. Vid en release samlas fragmenten in i CHANGELOG.md och
# tas bort. Format och regler: changelog.d/README.md.
#
#   tools/changelog.sh check               kontrollerar fragmentens format
#   tools/changelog.sh preview             visar "Unreleased" som den skulle se ut
#   tools/changelog.sh release VER [DATUM] samlar in fragmenten under ## [VER]
#                                          och tar bort dem (git rm)
#
# Ordning: nyast först, efter den commit som lade till fragmentet (git log).
# Fragment som inte är incheckade än räknas som nyast; lika tid sorteras på
# filnamn. Bara bash, coreutils, awk och git.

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

# Fragment sorterade nyast först.
sorted() {
    local f t
    fragments | while IFS= read -r f; do
        t=$(git log --diff-filter=A --format=%ct -1 -- "$f" 2>/dev/null || true)
        [ -n "$t" ] || t=9999999999   # inte incheckat: nyast
        printf '%s\t%s\n' "$t" "$f"
    done | sort -t "$(printf '\t')" -k1,1nr -k2,2 | cut -f2
}

check() {
    local f name first bad=0 n=0
    while IFS= read -r f; do
        n=$((n + 1))
        name=$(basename "$f")
        if ! [[ "$name" =~ ^[a-z0-9][a-z0-9.-]*\.md$ ]]; then
            echo "$f: filnamnet ska vara gemener, siffror, punkt och bindestreck (t.ex. dfs-step6-fuzz.md)" >&2
            bad=1
        fi
        first=$(head -n 1 "$f")
        if ! [[ "$first" =~ ^###\ [^[:space:]] ]]; then
            echo "$f: första raden ska vara en rubrik '### ...'" >&2
            bad=1
        fi
        if grep -qE '^#{1,2} ' "$f"; then
            echo "$f: rubriker på nivå 1-2 ('#', '##') hör till CHANGELOG.md, inte till ett fragment" >&2
            bad=1
        fi
        if [ "$(grep -cvE '^[[:space:]]*$' "$f")" -lt 2 ]; then
            echo "$f: fragmentet behöver minst en rad under rubriken" >&2
            bad=1
        fi
        if [ -n "$(tail -c 1 "$f")" ]; then
            echo "$f: sista raden saknar radslut" >&2
            bad=1
        fi
        if grep -q $'\r' "$f"; then
            echo "$f: CRLF-radslut, använd LF" >&2
            bad=1
        fi
    done < <(fragments)
    [ "$bad" -eq 0 ] || exit 1
    echo "changelog.d: $n fragment, formatet ok"
}

# Fragmenten nyast först, med en tom rad efter varje.
collect() {
    local f
    while IFS= read -r f; do
        # Ta bort avslutande tomma rader i fragmentet.
        awk '{ l[NR] = $0 } END { n = NR; while (n > 0 && l[n] ~ /^[[:space:]]*$/) n--; for (i = 1; i <= n; i++) print l[i] }' "$f"
        echo
    done < <(sorted)
}

preview() {
    echo "## [Unreleased]"
    echo
    collect
    # Det som redan står under "Unreleased" i CHANGELOG.md (från före fragmenten).
    awk '/^## \[Unreleased\]/ { on = 1; next } on && /^## \[/ { exit } on' "$LOG" | sed '/./,$!d'
}

release() {
    local ver=${1:?ange version, t.ex. tools/changelog.sh release 0.4}
    local date=${2:-$(date +%F)}
    local tmp files
    if grep -qF "## [$ver]" "$LOG"; then
        echo "$LOG har redan en sektion ## [$ver]" >&2
        exit 1
    fi
    grep -q '^## \[Unreleased\]' "$LOG" || { echo "$LOG saknar ## [Unreleased]" >&2; exit 1; }
    check >/dev/null
    tmp=$(mktemp)
    collect > "$tmp"
    # Ny tom "Unreleased", sedan versionen med fragmenten följda av det som
    # redan stod under "Unreleased".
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
    echo "Klart: ## [$ver] – $date i $LOG. Skriv en sammanfattning under rubriken och granska innan commit."
}

case "${1:-}" in
    check) check ;;
    preview) preview ;;
    release) shift; release "$@" ;;
    *) sed -n '9,12p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac

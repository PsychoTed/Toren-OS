#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# release-check.sh VERSION: is this commit the one to build release VERSION (such as 0.5 or 0.5.1) from?
# `make release-prepare` makes it so. The section of the version in CHANGELOG.md begins with a summary
# in words, which becomes the text of the release: `release-check.sh --summary VERSION` prints it.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "release-check.sh: $*" >&2; exit 1; }

# What stands between the version's heading and the first heading below it.
summary() {
    awk -v head="## [$1]" 'index($0, head) == 1 { on = 1; next } on && /^##/ { exit } on' CHANGELOG.md \
        | sed '/./,$!d'
}

only_summary=
if [ "${1:-}" = --summary ]; then only_summary=1; shift; fi
version=${1:-}
[[ "$version" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || fail "'$version' is not a version such as 0.5 or 0.5.1"
if [ -n "$only_summary" ]; then summary "$version"; exit; fi

full=$version
[[ "$version" == *.*.* ]] || full=$version.0
own=$(sed -n '0,/^version = /s/^version = "\(.*\)"$/\1/p' kernel/Cargo.toml)
[ "$own" = "$full" ] || fail "this commit is version $own, not $full: run make release-prepare VERSION=$version first"
grep -qF "## [$version]" CHANGELOG.md || fail "CHANGELOG.md has no section ## [$version]"
[ -n "$(summary "$version" | tr -d '[:space:]')" ] \
    || fail "write a summary in CHANGELOG.md, between ## [$version] and the first ###: it becomes the text of the release"
echo "release-check.sh: ready to build $version"

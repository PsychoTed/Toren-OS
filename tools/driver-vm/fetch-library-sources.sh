#!/bin/sh
# fetch-library-sources.sh APT OUT PACKAGE...: the source of packages that are installed here, in exactly their version, from Ubuntu into OUT. APT
# keeps lists of source packages, apart from this machine's own. apt checks Ubuntu's signature.
set -eu
mkdir -p "$1/lists/partial" "$2"
apt=$(realpath "$1") out=$(realpath "$2")
shift 2
# shellcheck disable=SC1091
. /etc/os-release
for suite in "$VERSION_CODENAME" "$VERSION_CODENAME-updates" "$VERSION_CODENAME-security"; do
    echo "deb-src [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://archive.ubuntu.com/ubuntu $suite main"
done >"$apt/sources.list"
from_ubuntu() {
    apt-get -q -o "Dir::Etc::SourceList=$apt/sources.list" -o Dir::Etc::SourceParts=/dev/null \
        -o "Dir::State::Lists=$apt/lists" -o "Dir::Cache=$apt" -o APT::Sandbox::User=root "$@"
}
from_ubuntu update
# shellcheck disable=SC2016
dpkg-query --show --showformat='${source:Package}=${source:Version}\n' "$@" | sort -u |
    while read -r package; do
        (cd "$out" && from_ubuntu source --download-only --only-source "$package") </dev/null || exit 1
    done

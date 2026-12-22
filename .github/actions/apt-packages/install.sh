#!/usr/bin/env bash
# install.sh DIR PACKAGE...: install the packages from the .deb files in DIR. If there are none, or
# they do not install, download from Ubuntu's servers and leave the .deb files in DIR.
set -euo pipefail

dir=$1
shift

mkdir -p -- "$dir"
if [ "$(dpkg-query -W -f '${db:Status-Status}\n' "$@" 2> /dev/null | grep -cx installed)" -eq $# ]; then
  echo "The image already has the packages."
  exit 0
fi

if compgen -G "$dir/*.deb" > /dev/null; then
  # With the image's package index apt would download the same versions again. With an empty one it
  # can only use the files, and fails if one is missing.
  index=$(mktemp -d)
  if sudo apt-get install -y --no-install-recommends -o Dir::State::Lists="$index" \
    -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= "$dir"/*.deb "$@"; then
    echo "Installed from the cache."
    exit 0
  fi
  echo "::warning::The cached packages did not install; downloading them instead."
fi

# Unused, and has failed the refresh before.
sudo rm -f -- /etc/apt/sources.list.d/*microsoft*.list /etc/apt/sources.list.d/*microsoft*.sources
sudo apt-get update
sudo apt-get clean
sudo apt-get install -y --no-install-recommends --download-only "$@"
rm -rf -- "$dir"
mkdir -p -- "$dir"
cp -- /var/cache/apt/archives/*.deb "$dir"/
sudo apt-get install -y --no-install-recommends "$@"
echo "Downloaded $(du -sh "$dir" | cut -f1) of packages."

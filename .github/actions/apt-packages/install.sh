#!/usr/bin/env bash
# install.sh DIR PACKAGE...: install the packages from the .deb files in DIR. If there are none, or
# they do not install, download from Ubuntu's servers and leave the .deb files in DIR.
set -euo pipefail

dir=$1
shift

if compgen -G "$dir/*.deb" > /dev/null; then
  # The names besides the files: a package whose file is missing must not go unnoticed.
  if sudo apt-get install -y --no-install-recommends "$dir"/*.deb "$@"; then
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
# Nothing to copy if the image already has every package.
find /var/cache/apt/archives -maxdepth 1 -name "*.deb" -exec cp -t "$dir" -- {} +
sudo apt-get install -y --no-install-recommends "$@"
echo "Downloaded $(du -sh "$dir" | cut -f1) of packages."

#!/bin/sh
# fetch-ubuntu.sh POOL_PATH SHA256 FILE: a file of Ubuntu's into FILE. From the archive, which has only the newest versions, or from the archive as it
# was on a day, which keeps all of them but does not always answer.
set -eu
for from in https://archive.ubuntu.com/ubuntu https://snapshot.ubuntu.com/ubuntu/20261229T000000Z; do
    if curl --fail --silent --show-error --location --retry 3 --connect-timeout 20 --speed-limit 1000 --speed-time 30 --output "$3" "$from/pool/$1" &&
        echo "$2  $3" | sha256sum --check; then
        exit 0
    fi
done
rm -f "$3"
echo "fetch-ubuntu.sh: $1 could not be fetched" >&2
exit 1

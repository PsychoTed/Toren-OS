#!/bin/bash
# parts.sh WORK: checksums of all that build.sh made on the way to Xwayland, to find what differs between two computers. The compiler's own
# list of files is left out: only the code, the data and what the configuration found.
set -euo pipefail
cd "$1/build"
grep -h '^#define' xwayland/include/*.h | grep -v "$1" | sort -u
find . -path ./satellite -prune -o -name '*.o' -print | sort | while read -r object; do
    objcopy --strip-debug --remove-section=.comment "$object" "$1/part.o"
    echo "$(sha256sum "$1/part.o" | cut -c1-16) $object"
done
find . -path ./satellite -prune -o -name '*.[ch]' -print | sort | xargs sha256sum | cut -c1-16,65-
dpkg-query --show

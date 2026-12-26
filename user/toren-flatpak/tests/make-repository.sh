#!/bin/bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Makes the small repository that the tests read (tests/repository, tests/key.gpg), with the tools that Flathub uses too:
#   sudo apt install flatpak ostree gnupg imagemagick
#   rustup target add x86_64-unknown-none
#   tests/make-repository.sh
# tests/newer has what is different when the server has a newer version of the app.
# The secret key is thrown away afterwards. tests/expected.txt is what the tools themselves read from the repository.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'gpgconf --homedir "$work/keys" --kill all; rm -r "$work"' EXIT
export SOURCE_DATE_EPOCH=1798200000
mkdir -m 700 "$work/keys"
make_key() { gpg --homedir "$work/keys" --batch --quiet --passphrase '' "$@"; }
# As Flathub has it: the key signs with a second one that belongs to it.
make_key --quick-gen-key 'Test repository' rsa3072 cert never
key=$(gpg --homedir "$work/keys" --list-keys --with-colons | awk -F: '/^fpr/ { print $10; exit }')
make_key --quick-add-key "$key" rsa3072 sign never
sign=(--gpg-sign="$key" --gpg-homedir="$work/keys")

runtime=$work/runtime
mkdir -p "$runtime/files/bin" "$runtime/files/etc" "$runtime/files/lib/empty"
printf '[Runtime]\nname=org.example.Platform\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Platform/x86_64/1\n' > "$runtime/metadata"
# Too large for a delta, and small when it is packed.
{ yes 'a line of a large library' || true; } | head -c 3000000 > "$runtime/files/lib/large.so"
printf '#!/bin/busybox sh\n' > "$runtime/files/bin/sh"
chmod 755 "$runtime/files/bin/sh"
printf 'Platform 1\n' > "$runtime/files/etc/platform"
ln -s ../bin/sh "$runtime/files/lib/shell"
# Its header needs wider offsets.
ln -s "$(printf 'long/%.0s' {1..60})end" "$runtime/files/lib/far"

app=$work/app
mkdir -p "$app/files/bin" "$app/files/share" "$app/export"
printf '[Application]\nname=org.example.Hello\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Platform/x86_64/1\ncommand=hello\n\n[Context]\nshared=network;ipc;\nsockets=wayland;pulseaudio;\nfilesystems=home;\n' > "$app/metadata"
rustc --edition 2024 --target x86_64-unknown-none -C opt-level=s -C strip=symbols -C panic=abort -o "$app/files/bin/hello" app/hello.rs
printf 'Hello, world\n' > "$app/files/share/text"
cp "$app/files/share/text" "$app/files/share/same text"
# What people read about the app, and its picture: a blue square.
about=$app/files/share/app-info
mkdir -p "$about/xmls" "$about/icons/flatpak/64x64"
gzip -n < app/about.xml > "$about/xmls/org.example.Hello.xml.gz"
convert -size 64x64 xc:'#3465a4' -define png:exclude-chunks=all "$about/icons/flatpak/64x64/org.example.Hello.png"

repository=$work/repository
export_it() {
    local time
    time=$(date --utc --date="@$SOURCE_DATE_EPOCH" --iso-8601=seconds)
    flatpak build-export --timestamp="$time" "${sign[@]}" "$@" > /dev/null
}
export_it --runtime --files=files "$repository" "$runtime" 1
export_it --subset=verified "$repository" "$app" stable
sed -i s/org.example.Hello/org.example.Other/ "$app/metadata"
# Nothing is known of this one but its name.
mv "$about" "$work/about"
export_it --end-of-life='Nobody has time' "$repository" "$app" stable
# What Toren fetches, copied to the folder $1.
publish() {
    local to=$1 delta file object objects commit appstream
    flatpak build-update-repo --generate-static-deltas "${sign[@]}" "$repository" > /dev/null

    rm -rf "$to"
    mkdir -p "$to"/summaries "$to"/objects
    cp "$repository"/summary.idx{,.sig} "$to"/
    cp "$repository"/summaries/*.gz "$to"/summaries/
    cp -r "$repository/deltas" "$to"/
    # Those between two versions, which Toren does not read yet.
    rm -rf "$to"/deltas/*/*-*
    # Only the files that the deltas leave out.
    for delta in $(ostree --repo="$repository" static-delta list); do
        for file in $(ostree --repo="$repository" static-delta show "$delta" | grep -E '^  [0-9a-f]{64}$'); do
            mkdir -p "$to/objects/${file:0:2}"
            cp "$repository/objects/${file:0:2}/${file:2}.filez" "$to/objects/${file:0:2}/"
        done
    done
    # The list of what people read, which nobody fetches as a delta.
    appstream=appstream2/x86_64
    commit=$(ostree --repo="$repository" rev-parse "$appstream")
    objects=$(ostree --repo="$repository" ls -R -C -X "$commit" | grep -oE '[0-9a-f]{64}')
    for object in $commit $objects; do
        for file in "$repository/objects/${object:0:2}/${object:2}".{commit,dirtree,filez}; do
            [ -e "$file" ] || continue
            mkdir -p "$to/objects/${object:0:2}"
            cp "$file" "$to/objects/${object:0:2}/"
        done
    done
}
publish repository
gpg --homedir "$work/keys" --export "$key" > key.gpg
for name in runtime/org.example.Platform/x86_64/1 app/org.example.{Hello,Other}/x86_64/stable; do
    commit=$(cat "$repository/refs/heads/$name")
    echo "$name $commit"
    ostree --repo="$repository" ls -R -C "$commit"
done > expected.txt

export SOURCE_DATE_EPOCH=$((SOURCE_DATE_EPOCH + 86400))
sed -i s/org.example.Other/org.example.Hello/ "$app/metadata"
mv "$work/about" "$about"
printf 'Hello again, world\n' > "$app/files/share/text"
export_it --subset=verified "$repository" "$app" stable
publish newer
(cd repository && find . -type f) | while read -r file; do
    if cmp -s "repository/$file" "newer/$file"; then rm "newer/$file"; fi
done
find newer -type d -empty -delete

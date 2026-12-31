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
printf '[Runtime]\nname=org.example.Platform\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Platform/x86_64/1\n\n[Extension org.example.Platform.Locale]\ndirectory=share/runtime/locale\n\n[Extension org.freedesktop.Platform.GL]\nversions=1;1-extra;1.4\nversion=1.4\ndirectory=lib/GL\nsubdirectories=true\nno-autodownload=true\n' > "$runtime/metadata"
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
printf '[Application]\nname=org.example.Hello\nruntime=org.example.Platform/x86_64/1\nsdk=org.example.Platform/x86_64/1\ncommand=hello\n\n[Context]\nshared=network;ipc;\nsockets=wayland;pulseaudio;\nfilesystems=home;\n\n[Extension org.example.Hello.Locale]\ndirectory=share/runtime/locale\nlocale-subset=true\n\n[Extension org.example.Hello.Words]\ndirectory=share/more/words\n\n[Extension org.example.Hello.Debug]\ndirectory=lib/debug\nno-autodownload=true\n' > "$app/metadata"
rustc --edition 2024 --target x86_64-unknown-none -C opt-level=s -C strip=symbols -C panic=abort -o "$app/files/bin/hello" app/hello.rs
printf 'Hello, world\n' > "$app/files/share/text"
cp "$app/files/share/text" "$app/files/share/same text"
# What people read about the app, and its picture: a blue square.
about=$app/files/share/app-info
mkdir -p "$about/xmls" "$about/icons/flatpak/64x64"
gzip -n < app/about.xml > "$about/xmls/org.example.Hello.xml.gz"
convert -size 64x64 xc:'#3465a4' -define png:exclude-chunks=all "$about/icons/flatpak/64x64/org.example.Hello.png"

# The translations are apart from what they belong to, which has links to where they come. An app has empty folders there
# too, and Flathub's runtimes have none.
translate() {
    local of=$1 name=$2 ref=$3 language
    mkdir -p "$of/files/share/locale" "$work/$name/files"
    printf '[Runtime]\nname=%s\n\n[ExtensionOf]\nref=%s\n' "$name" "$ref" > "$work/$name/metadata"
    for language in de sv; do
        ln -s "../runtime/locale/$language/share/$language" "$of/files/share/locale/$language"
        mkdir -p "$work/$name/files/$language/share/$language/LC_MESSAGES"
        printf '%s in %s\n' "$name" "$language" > "$work/$name/files/$language/share/$language/LC_MESSAGES/hello.mo"
    done
}
translate "$runtime" org.example.Platform.Locale runtime/org.example.Platform/x86_64/1
translate "$app" org.example.Hello.Locale app/org.example.Hello/x86_64/stable
mkdir -p "$app/files/share/runtime/locale/"{de,sv}
# The C library's own files, of which two are the same.
mkdir -p "$work/org.example.Platform.Locale/files/sv/lib/sv_SE.utf8"
printf 'sv_SE' | tee "$work/org.example.Platform.Locale/files/sv/lib/sv_SE.utf8/"LC_{TIME,PAPER} > /dev/null

# A part of the app that comes apart from it. The app has an empty folder where it belongs.
mkdir -p "$app/files/share/more/words" "$app/files/lib/debug" "$work/words/files/short"
printf '[Runtime]\nname=org.example.Hello.Words\n\n[ExtensionOf]\nref=app/org.example.Hello/x86_64/stable\n' > "$work/words/metadata"
printf 'yes\nno\n' > "$work/words/files/short/list"

# What draws with the graphics card, for all apps on this runtime.
mkdir -p "$work/drivers/files/lib"
printf '[Runtime]\nname=org.freedesktop.Platform.GL.default\n\n[ExtensionOf]\nref=runtime/org.example.Platform/x86_64/1\n' > "$work/drivers/metadata"
printf 'draws\n' > "$work/drivers/files/lib/libdriver.so"

repository=$work/repository
export_it() {
    local time
    time=$(date --utc --date="@$SOURCE_DATE_EPOCH" --iso-8601=seconds)
    flatpak build-export --timestamp="$time" "${sign[@]}" "$@" > /dev/null
}
export_it --runtime --files=files "$repository" "$runtime" 1
export_it --subset=verified "$repository" "$app" stable
export_it --runtime --files=files "$repository" "$work/org.example.Platform.Locale" 1
export_it --runtime --files=files "$repository" "$work/org.example.Hello.Locale" stable
export_it --runtime --files=files "$repository" "$work/words" stable
export_it --runtime --files=files "$repository" "$work/drivers" 1
# This one says that it has translations and another part, and the server has none.
sed -i s/org.example.Hello/org.example.Other/g "$app/metadata"
# Nothing is known of this one but its name.
mv "$about" "$work/about"
export_it --end-of-life='Nobody has time' "$repository" "$app" stable
# What Toren fetches, copied to the folder $1.
publish() {
    local to=$1 delta file object objects commit name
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
    # What nobody fetches as a delta: the list of what people read, and the translations, of which they want one language.
    for name in appstream2/x86_64 runtime/org.example.{Platform.Locale/x86_64/1,Hello.Locale/x86_64/stable}; do
        commit=$(ostree --repo="$repository" rev-parse "$name")
        objects=$(ostree --repo="$repository" ls -R -C -X "$commit" | grep -oE '[0-9a-f]{64}')
        for object in $commit $objects; do
            for file in "$repository/objects/${object:0:2}/${object:2}".{commit,dirtree,filez}; do
                [ -e "$file" ] || continue
                mkdir -p "$to/objects/${object:0:2}"
                cp "$file" "$to/objects/${object:0:2}/"
            done
        done
    done
}
publish repository
gpg --homedir "$work/keys" --export "$key" > key.gpg
for name in runtime/org.example.Platform/x86_64/1 app/org.example.{Hello,Other}/x86_64/stable runtime/org.{example.Hello.Words/x86_64/stable,freedesktop.Platform.GL.default/x86_64/1}; do
    commit=$(cat "$repository/refs/heads/$name")
    echo "$name $commit"
    ostree --repo="$repository" ls -R -C "$commit"
done > expected.txt

export SOURCE_DATE_EPOCH=$((SOURCE_DATE_EPOCH + 86400))
sed -i s/org.example.Other/org.example.Hello/g "$app/metadata"
mv "$work/about" "$about"
printf 'Hello again, world\n' > "$app/files/share/text"
export_it --subset=verified "$repository" "$app" stable
# Newer is what is signed in a later second.
sleep 1
publish newer
(cd repository && find . -type f) | while read -r file; do
    if cmp -s "repository/$file" "newer/$file"; then rm "newer/$file"; fi
done
find newer -type d -empty -delete

// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an app that is Wine gets besides what every app gets (`app.rs`): Toren's colours and font for the Windows programs
//! in it, and a start that ends with the last of them. Nothing here depends on who built that Wine.
//!
//! Proton (ADR-0072) is a Wine too, with other libraries for Direct3D. A `C:` can go from one to the other: that is as if it got
//! another version of Wine.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use linux_image::places::{HOME, PREFIX, PROTON};
use toren_linux::{Files, HostError, Kind, Node};
use toren_settings::Palette;

/// The program of such an app.
const WINE: &[u8] = b"/app/bin/wine";
/// Where Wine's own files are in an app that is Wine, and what else has to be said to find them. The scripts call it `wines`.
const PLAIN: &str = "wines=/app\n";
/// The same for Proton. Its own start script is in Python, wants Steam's folders and asks a server at each start, and none of what
/// it does besides this is needed here. Its programs for drawing (Vulkan) say where they are with a path that is not theirs here.
/// The first is for a graphics card (`graphics.rs`), and without one the second draws with the processor. The runtime's libraries
/// come before Proton's own copies: one of those is older than what the runtime's SDL needs, and then the service for game
/// controllers never answers.
const GAMES: &str = r#"wines=/app/files
export PATH=$wines/lib/wine/x86_64-unix:$wines/bin:$PATH
export LD_LIBRARY_PATH=/usr/lib/x86_64-linux-gnu:$wines/lib/x86_64-linux-gnu:/app/graphics/lib:$LD_LIBRARY_PATH
export WINEARCH=wow64 WINEDLLPATH=$wines/lib/vkd3d:$wines/lib/wine WINE_GRAPHICS_DRIVER=wayland
export VK_DRIVER_FILES=/tmp/virtio.json:/tmp/lvp.json
for each in virtio lvp; do
    sed 's|"[^"]*/lib/\(libvulkan_\)|"/app/graphics/lib/\1|' /app/graphics/vulkan/icd.d/${each}_icd.x86_64.json > /tmp/$each.json
done
"#;
/// The first program ends the app, and an installer often starts what it installed as its last step. So a shell waits for all
/// Windows programs. The first start of all makes the user's `C:`. Wine itself waits only five minutes for that, and then starts
/// the program without the files that are still missing, so it is a step of its own here. From the Apps menu there is no
/// program to start, so there Wine shows its own window with the files.
const TERMINAL: &str =
    "[ -e \"$HOME/.wine/system.reg\" ] || { wine wineboot --init; wineserver -w; }
list_font
[ $# -gt 0 ] || set -- explorer
wine \"$@\"
status=$?
wineserver -w
exit $status";

/// For a `C:` of a user's, to put files that are the same in Wine's own folder there: links to those take no room, and
/// Windows programs may read them and not change them. Such a `C:` has 100 MB instead of 340. What installers bring along
/// themselves, the libraries of Microsoft's compilers and of DirectX, stays files that they can write.
const SHARE: &str = r#"
kept='^(api-ms-win-crt-|atl1|concrt1|d3dcompiler_|d3dcsx|d3dx|mfc1|msvc[pr]1|ucrtbase|vcamp1|vccorlib1|vcomp1|vcruntime1|x3daudio|xactengine|xapofx|xaudio|xinput)'
sums() { (cd "$1" && md5sum -- * 2>/dev/null | sort); }
share() {
    own=$HOME/.wine/drive_c/windows/$1
    theirs=$wines/lib/wine/$2
    sums "$own" > /tmp/own
    sums "$theirs" | comm -12 /tmp/own - | cut -c35- | grep -Eiv "$kept" |
        sed "s|^|$theirs/|" | xargs -r ln -sf -t "$own"
}
share_all() {
    share system32 x86_64-windows
    share system32/drivers x86_64-windows
    share syswow64 i386-windows
}
# Have this Wine bring the `C:` up to date. The links in it can lead to the files of another one, which are not there now. They have
# to lead to its own from the start: some of its programs run already while the others are put there.
renew() {
    for each in system32:x86_64 system32/drivers:x86_64 syswow64:i386; do
        own=$HOME/.wine/drive_c/windows/${each%:*}
        theirs=$wines/lib/wine/${each#*:}-windows
        find "$own" -maxdepth 1 -type l -lname '/app/*' -printf '%f\n' -delete | sort > /tmp/own
        ls "$theirs" | sort | comm -12 /tmp/own - | sed "s|^|$theirs/|" | xargs -r ln -s -t "$own"
    done
    draw
    # Wine does the same by itself before its first program if this is not the time of its list of files. Then it would be done twice.
    stat -c %Y "$wines/share/wine/wine.inf" > "$HOME/.wine/.update-timestamp"
    wine wineboot --update
    wineserver -w
    share_all
    draw
}
"#;
/// What draws for Direct3D is not Wine's own in Proton, which has it beside that. It takes the place of Wine's: some programs look
/// for the files. All of it is links, so [`SHARE`] takes them away again when the `C:` goes to another Wine.
const DRAW: &str = r#"
draw() {
    for each in system32:x86_64 syswow64:i386; do
        for from in dxvk vkd3d-proton; do
            set -- "$wines/lib/wine/$from/${each#*:}-windows"/*.dll
            [ ! -e "$1" ] || ln -sf "$@" "$HOME/.wine/drive_c/windows/${each%:*}/"
        done
    done
}
"#;

/// Make the `C:` that those of all the user's Windows programs begin as (ADR-0038). `$1`: Wine's version. No program of the
/// user's runs here. Without `Z:`, which would be all that Wine sees.
const MAKE: &str = r#"
rm -rf "$HOME/.wine"
wine wineboot --init
wineserver -w
[ -e "$HOME/.wine/system.reg" ] || exit 1
share_all
rm -f "$HOME/.wine/dosdevices/z:"
sync
echo "$1" > "$HOME/.wine/toren-version"
"#;

/// Start a Windows program in its own `C:`. `W:` is Wine's own folder with its parts ([`PARTS`]): it only finds Mono there through a
/// drive, which `Z:` is elsewhere. The desktop's worker (`user/shell/src/target/wine.rs`) says in a line for each start
/// where the file is: the first one is there from the start, and more come while programs run. After a tab
/// it can have the number of a folder in `/picked`, with a file for the program to open. `$1`: Wine's version. A newer one
/// brings the `C:` up to date first.
///
/// Wine has a desktop, a program of its own that all windows need. The first program with a window makes Wine start it, but only
/// waits some seconds. On a slow or busy computer the program then goes on without, and never gets a window. So the desktop is
/// started here, and has written down through what it draws before the first program starts. It ends a second after its last user,
/// which can be while the next program still loads. So a `cmd` that waits for a key uses it as well. Its input ends when `starts`
/// is empty: when `wine start` for the last program that was started here has ended, and no program runs that is not Wine's own. It
/// waits for a program, but not for one that a shortcut names, nor for what an installer opens as its last step. How long such a one
/// takes until it uses the desktop nobody can say: from a USB stick it can be minutes.
const START: &str = r#"
exec 3<&0 </dev/null
cd "$HOME/.wine/drive_c"
ln -sfn "$wines/share/wine" ../dosdevices/w:
if [ "$(cat "$HOME/.wine/toren-version")" != "$1" ]; then
    # Whichever Wine comes next does it again if this one is interrupted.
    echo > "$HOME/.wine/toren-version"
    renew
    echo "$1" > "$HOME/.wine/toren-version"
fi
list_font
dialogs
starts=$(mktemp -d)
tab=$(printf '\t')
start() {
    mark=$(mktemp -p "$starts")
    program=${1%%$tab*}
    number=${1#"$program"}
    number=${number#?}
    set -- "$program"
    [ -z "$number" ] || set -- "$program" "T:\\$number\\$(ls -A "/picked/$number")"
    echo "toren: started ${program##*/}"
    begun=$(date +%s)
    cd "${program%/*}" && wine start /wait /unix "$@"
    while others; do sleep 5; done
    echo "toren: ${program##*/} and what it started ended after $(($(date +%s) - begun)) s"
    rm "$mark"
}
# Whether a Windows program runs besides those that Wine always has. Those are in the `C:`'s own Windows folder, and which they are
# differs between Wines. An installer there counts, but not the service that waits for one. This script's own line has names too.
# Linux shows what Wine wrote over a program's line, and Toren the line that it was started with, where Wine itself comes first.
wines_own='^[^:]*[a-z]:\\windows\\|(^|[^a-z0-9_ .\\/-])(explorer|start)\.exe|echo up & pause'
installer='^[^:]*[a-z]:\\windows\\[a-z0-9]+\\msiexec\.exe'
others() {
    [ "$({
        grep -aiEL "$wines_own" /proc/[0-9]*/cmdline | xargs -r grep -aiEl '\.(exe|com|scr|bat|cmd|msi)'
        grep -aiEl "$installer" /proc/[0-9]*/cmdline | xargs -r grep -zixL /v
    } 2>/dev/null)" ]
}
started() {
    set -- "$starts"/*
    [ -e "$1" ]
}
has_driver() {
    wine reg query 'HKLM\System\CurrentControlSet\Control\Video' /s /v GraphicsDriver >/dev/null 2>&1
}
up=$(mktemp)
: > "$starts/desktop"
# By its name alone, Wine's `start` starts it, which uses the desktop itself.
while started; do sleep 5; done 3<&- | wine cmd /c 'echo up & pause' 3<&- >"$up" &
holder=$!
until [ -s "$up" ] || ! kill -0 $holder; do sleep 0.1; done
# It can end before that, when it has waited too long for the rest of Wine, or finds another one that is not done either.
for try in $(seq 30); do
    wine 'C:\windows\system32\explorer.exe' /desktop 3<&- &
    desktop=$!
    until has_driver; do
        kill -0 $desktop 2>/dev/null || { sleep 1; has_driver && break 2; continue 2; }
        sleep 0.1
    done
    break
done
has_driver || echo "toren: Wine has no desktop"
IFS= read -r program <&3
while IFS= read -r next <&3; do (start "$next") 3<&- & done &
(start "$program") 3<&-
rm "$starts/desktop"
wineserver -w
"#;

/// The word before Wine's version with which the desktop's worker asks for [`MAKE`]. Any other is for [`START`].
const NEW: &[u8] = b"new";

/// Wine's parts for .NET (Mono) and for web pages (Gecko) are packages of their own. Where one is missing, Wine would ask at the
/// first start whether to fetch it, so it is told to do without. [`DIALOGS`] has the reason for `comdlg32`.
const PARTS: &str = r#"
off=
[ "$(ls -A "$wines/share/wine/mono" 2>/dev/null)" ] || off=mscoree
[ "$(ls -A "$wines/share/wine/gecko" 2>/dev/null)" ] || off=$off,mshtml
export WINEDLLOVERRIDES="comdlg32=native,builtin${off:+;${off#,}=}"
[ $wines = /app ] || WINEDLLOVERRIDES="$WINEDLLOVERRIDES;d3d8,d3d9,d3d10core,d3d11,d3d12,d3d12core,dxgi=n;winewayland.drv=b"
"#;

/// Where [`put_dialogs`] puts what gives Windows programs the desktop's own dialog for files (`user/wine-dialogs`).
const DIALOGS_FOLDER: [&[u8]; 2] = [b"etc", b"toren"];
/// Its library stands where a `C:` has Wine's, which gets the name beside it that ours knows it by. At each start, since an older
/// `C:` has Wine's own, and so does one that was just brought up to date. What the user picks comes in `/picked`, which programs
/// find as `T:`. All of the user's files are `U:`, which shows nothing unless the user lets the program have them.
const DIALOGS: &str = r#"
dialogs() {
    for each in system32:x86_64 syswow64:i386; do
        own=$HOME/.wine/drive_c/windows/${each%:*}
        ours=/etc/toren/comdlg32-${each#*:}.dll
        [ -d "$own" ] && [ -e "$ours" ] || continue
        ln -sf "$wines/lib/wine/${each#*:}-windows/comdlg32.dll" "$own/wcomdlg32.dll"
        ln -sf "$ours" "$own/comdlg32.dll"
        ln -sfn /picked "$HOME/.wine/dosdevices/t:"
    done
    ln -sfn /user "$HOME/.wine/dosdevices/u:"
}
"#;

/// Put Toren's font (`FONT_FILE`) in the list of the fonts that are installed in Windows, as an installer of fonts does. Programs that
/// draw text with DirectWrite only find fonts through it. [`prepare`] has told Wine that this one stands in for `Arial`, and where
/// it was missing in the list Steam wrote an error report at each start. The list is in the computer's part of the registry, a file of
/// several MiB that Wine only reads when its server starts, so this comes before any Windows program.
const LIST_FONT: &str = r#"
list_font() {
    registry=$HOME/.wine/system.reg
    line='"Noto Sans (TrueType)"="NotoSans-Regular.ttf"'
    [ -f "$registry" ] && ! grep -qxF "$line" "$registry" || return 0
    # Below the line with the time, which follows the key's name.
    sed -i '/^\[Software\\\\Microsoft\\\\Windows NT\\\\CurrentVersion\\\\Fonts\]/{n;s/$/\n'"$line"'/}' "$registry"
}
"#;

/// An X server of the app's own, for Windows programs that need one ([`put_x_server`]). Wine takes X11 before Wayland if it finds both, so
/// without the server the programs start as others do. It has to be there before Wine's desktop, which decides for all windows.
/// `-ac`: whoever is in the app may use it, and nobody else can reach it. What an earlier start has left behind in `/tmp` would be
/// taken for a server that runs.
const X_SERVER: &str = r#"
x_server=/etc/toren/x11
if [ -x "$x_server/xwayland-satellite" ]; then
    rm -f /tmp/.X0-lock /tmp/.X11-unix/X0
    PATH=$x_server:$PATH "$x_server/xwayland-satellite" :0 -ac -nolisten tcp </dev/null &
    server=$!
    until [ -S /tmp/.X11-unix/X0 ] || ! kill -0 $server; do sleep 0.1; done
    if kill -0 $server; then export DISPLAY=:0; else echo "toren: no X server"; fi
fi
"#;
/// Where its two programs are, by the names that the second one knows the first by.
const X_SERVER_FOLDER: [&[u8]; 3] = [DIALOGS_FOLDER[0], DIALOGS_FOLDER[1], b"x11"];
const X_SERVER_PROGRAMS: [&[u8]; 2] = [b"Xwayland", b"xwayland-satellite"];

/// No notes about what Wine itself lacks, of which there are many.
pub const ENVIRONMENT: [&[u8]; 1] = [b"WINEDEBUG=fixme-all"];

/// What Wine's folder has in it.
const REGISTRY: &[u8] = b"user.reg";
const NEW_REGISTRY: &[u8] = b"user.reg.toren";
const FONTS: [&[u8]; 3] = [b"drive_c", b"windows", b"Fonts"];
const FONT_FILE: &[u8] = b"NotoSans-Regular.ttf";
/// The family that the file says it is.
const FONT_NAME: &str = "Noto Sans";

pub fn is_wine(name: &[u8]) -> bool {
    [WINE, PROTON.as_bytes()].contains(&name)
}

/// Whether the desktop's worker wants the `C:` made that the others begin as.
pub fn makes_windows(args: &[&[u8]]) -> bool {
    args.get(1) == Some(&NEW)
}

/// The script for Wine, and its arguments, from those that begin with [`WINE`]. `is_desktop`: the desktop starts it, and not a
/// command in a terminal. `x11`: the programs need an X server.
pub fn arguments(args: &[&[u8]], is_desktop: bool, x11: bool) -> Vec<Vec<u8>> {
    let server = if x11 { X_SERVER } else { "" };
    let (script, given) = match is_desktop {
        true if makes_windows(args) => ([PARTS, SHARE, DRAW, MAKE].concat(), 2),
        true => (
            [PARTS, SHARE, DRAW, DIALOGS, LIST_FONT, server, START].concat(),
            2,
        ),
        false => ([PARTS, DIALOGS, LIST_FONT, TERMINAL].concat(), 1),
    };
    let place = match args.first() {
        Some(name) if *name == PROTON.as_bytes() => GAMES,
        _ => PLAIN,
    };
    let script = [place, &script].concat();
    let given = args.iter().skip(given).map(|arg| arg.to_vec());
    [
        b"/usr/bin/sh".to_vec(),
        b"-c".to_vec(),
        script.into_bytes(),
        b"wine".to_vec(),
    ]
    .into_iter()
    .chain(given)
    .collect()
}

/// The name of the Windows program that a process is, from its arguments with a zero after each. `None` for one of Wine's own, and
/// for what is no Windows program.
pub fn program_name(args: &[u8]) -> Option<&str> {
    let is_path = |arg: &&[u8]| matches!(arg, [_, b':', b'\\', ..]);
    let path = args.split(|byte| *byte == 0).take(3).find(is_path)?;
    let path = core::str::from_utf8(path).ok()?;
    let folder = path.get(3..)?.split('\\').next()?;
    let name = path.rsplit('\\').next()?;
    (!folder.eq_ignore_ascii_case("windows") && !name.is_empty()).then_some(name)
}

/// The colours from the word that the shell wrote.
pub fn colours(word: &str) -> Option<Palette> {
    let mut bytes = [0; Palette::BYTES];
    let (pairs, []) = word.as_bytes().as_chunks::<2>() else {
        return None;
    };
    if pairs.len() != bytes.len() {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(pairs) {
        let digit = |at: usize| char::from(pair[at]).to_digit(16);
        *byte = (digit(0)? * 16 + digit(1)?) as u8;
    }
    Some(Palette::from_bytes(&bytes))
}

/// Give Windows programs Toren's look, before the first of them starts. Without an error or a change if the user's Windows
/// has it already.
pub fn prepare(files: &mut impl Files, palette: &Palette, font: &[u8]) -> Result<(), HostError> {
    let root = files.root();
    let home = files.lookup(root, HOME.as_bytes())?.0;
    let prefix = folder(files, home, PREFIX.as_bytes())?;
    let mut fonts = prefix;
    for name in FONTS {
        fonts = folder(files, fonts, name)?;
    }
    let there = files.lookup(fonts, FONT_FILE);
    if there.map_or(0, |(_, about)| about.size) != font.len() as u64 {
        replace(files, fonts, FONT_FILE, font)?;
    }
    let old = match files.lookup(prefix, REGISTRY) {
        Ok((_, about)) if about.kind != Kind::File || about.size > wine_look::LONGEST => {
            return Ok(());
        }
        Ok((file, about)) => read(files, file, about.size)?,
        Err(HostError::NotFound) => Vec::new(),
        Err(e) => return Err(e),
    };
    let Ok(old) = String::from_utf8(old) else {
        return Ok(());
    };
    let Some(new) = wine_look::apply(&old, palette, FONT_NAME) else {
        return Ok(());
    };
    replace(files, prefix, NEW_REGISTRY, new.as_bytes())?;
    // In one step, so that the user's settings are never half there.
    files.rename(prefix, NEW_REGISTRY, prefix, REGISTRY)
}

/// Put the program and the libraries of `user/wine-dialogs` in the app's folder, by their names, unless they are there.
pub fn put_dialogs(files: &mut impl Files, parts: &[(&[u8], &[u8])]) -> Result<(), HostError> {
    put(files, &DIALOGS_FOLDER, parts)
}

/// Put the two programs of the X server (`tools/x11`) where [`X_SERVER`] looks for them.
pub fn put_x_server(files: &mut impl Files, programs: [&[u8]; 2]) -> Result<(), HostError> {
    let [server, windows] = X_SERVER_PROGRAMS;
    let parts = [(server, programs[0]), (windows, programs[1])];
    put(files, &X_SERVER_FOLDER, &parts)
}

/// Put programs in a folder, which is made if it is missing. One that is there already is left alone, and an empty one is none.
fn put(files: &mut impl Files, path: &[&[u8]], parts: &[(&[u8], &[u8])]) -> Result<(), HostError> {
    let mut to = files.root();
    for name in path {
        to = folder(files, to, name)?;
    }
    for (name, bytes) in parts.iter().filter(|(_, bytes)| !bytes.is_empty()) {
        let is_there = match files.lookup(to, name) {
            Ok((file, about)) if about.size == bytes.len() as u64 => holds(files, file, bytes)?,
            _ => false,
        };
        if !is_there {
            replace_as(files, to, name, bytes, 0o755)?;
        }
    }
    Ok(())
}

/// Whether the file begins with `bytes`. In parts, because the runtime has little memory of its own.
fn holds(files: &mut impl Files, file: Node, bytes: &[u8]) -> Result<bool, HostError> {
    let mut part = vec![0; 64 << 10];
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        let room = rest.len().min(part.len());
        let len = files.read_file(file, at as u64, &mut part[..room])?;
        if len == 0 || part[..len] != rest[..len] {
            return Ok(false);
        }
        at += len;
    }
    Ok(true)
}

fn folder(files: &mut impl Files, above: Node, name: &[u8]) -> Result<Node, HostError> {
    match files.lookup(above, name) {
        Ok((node, about)) if about.kind == Kind::Folder => Ok(node),
        // Such as a link: then somebody else decides how it looks.
        Ok(_) => Err(HostError::NotSupported),
        Err(HostError::NotFound) => files.create(above, name, Kind::Folder, 0o755),
        Err(e) => Err(e),
    }
}

fn read(files: &mut impl Files, file: Node, size: u64) -> Result<Vec<u8>, HostError> {
    let mut bytes = vec![0; size as usize];
    let mut len = 0;
    while let Some(rest) = bytes.get_mut(len..).filter(|rest| !rest.is_empty()) {
        match files.read_file(file, len as u64, rest)? {
            0 => break,
            more => len += more,
        }
    }
    bytes.truncate(len);
    Ok(bytes)
}

fn make_room(files: &mut impl Files, folder: Node, name: &[u8]) -> Result<(), HostError> {
    match files.remove(folder, name) {
        Err(HostError::NotFound) => Ok(()),
        done => done,
    }
}

/// A new file, instead of one that may be there.
fn replace(
    files: &mut impl Files,
    folder: Node,
    name: &[u8],
    bytes: &[u8],
) -> Result<(), HostError> {
    replace_as(files, folder, name, bytes, 0o644)
}

fn replace_as(
    files: &mut impl Files,
    folder: Node,
    name: &[u8],
    bytes: &[u8],
    permissions: u16,
) -> Result<(), HostError> {
    make_room(files, folder, name)?;
    let file = files.create(folder, name, Kind::File, permissions)?;
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        at += files.write_file(file, at as u64, rest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_linux::ram::Tree;
    use toren_settings::NIGHT;

    fn find(files: &mut Tree, path: &str) -> Option<Vec<u8>> {
        let mut node = files.root();
        let mut size = 0;
        for name in path.split('/') {
            let (next, about) = files.lookup(node, name.as_bytes()).ok()?;
            (node, size) = (next, about.size);
        }
        Some(read(files, node, size).unwrap())
    }

    #[test]
    fn a_new_user_and_one_with_settings() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        prepare(&mut files, &NIGHT, b"a font").unwrap();
        let registry = find(&mut files, "home/.wine/user.reg").unwrap();
        assert!(registry.starts_with(b"WINE REGISTRY Version 2\n"));
        let font = "home/.wine/drive_c/windows/Fonts/NotoSans-Regular.ttf";
        assert_eq!(find(&mut files, font).unwrap(), b"a font");

        // The user has changed something since.
        let prefix = files.lookup(home, PREFIX.as_bytes()).unwrap().0;
        let own = [&registry[..], b"\n[Own] 1\n\"Is\"=\"kept\"\n"].concat();
        replace(&mut files, prefix, REGISTRY, &own).unwrap();
        prepare(&mut files, &NIGHT, b"a font").unwrap();
        assert_eq!(find(&mut files, "home/.wine/user.reg").unwrap(), own);

        // Another theme.
        let other = Palette {
            surface: [1, 2, 3],
            ..NIGHT
        };
        prepare(&mut files, &other, b"a newer font").unwrap();
        let text = String::from_utf8(find(&mut files, "home/.wine/user.reg").unwrap()).unwrap();
        assert!(text.contains("\"Menu\"=\"1 2 3\"") && text.contains("\"Is\"=\"kept\""));
        assert_eq!(find(&mut files, font).unwrap(), b"a newer font");
        assert_eq!(find(&mut files, "home/.wine/user.reg.toren"), None);
    }

    #[test]
    fn the_dialogs_are_those_of_this_toren() {
        let mut files = Tree::new(|| 0);
        put_dialogs(&mut files, &[(b"ask", b"a program"), (b"b", b"")]).unwrap();
        assert_eq!(find(&mut files, "etc/toren/ask").unwrap(), b"a program");
        assert_eq!(find(&mut files, "etc/toren/b"), None);
        put_dialogs(&mut files, &[(b"ask", b"a newer 1")]).unwrap();
        assert_eq!(find(&mut files, "etc/toren/ask").unwrap(), b"a newer 1");
        let mut node = files.root();
        for name in [&b"etc"[..], b"toren", b"ask"] {
            node = files.lookup(node, name).unwrap().0;
        }
        assert_eq!(files.metadata(node).unwrap().permissions, 0o755);
    }

    #[test]
    fn the_x_server_is_that_of_this_toren() {
        let mut files = Tree::new(|| 0);
        let mut server = vec![7; 200_000];
        for _ in 0..2 {
            // Only the end differs the second time.
            *server.last_mut().unwrap() += 1;
            put_x_server(&mut files, [&server, b"windows"]).unwrap();
            assert_eq!(find(&mut files, "etc/toren/x11/Xwayland").unwrap(), server);
        }
        let path = "etc/toren/x11/xwayland-satellite";
        assert_eq!(find(&mut files, path).unwrap(), b"windows");
        let start: &[&[u8]] = &[WINE, b"own", b"v1"];
        let script = |x11| String::from_utf8(arguments(start, true, x11)[2].clone()).unwrap();
        let (with, without) = (script(true), script(false));
        assert_eq!(with.replace(X_SERVER, ""), without);
        for path in [X_SERVER_FOLDER[2], X_SERVER_PROGRAMS[1]] {
            assert!(X_SERVER.contains(core::str::from_utf8(path).unwrap()));
        }
    }

    #[test]
    fn only_the_users_windows_programs_have_a_name() {
        for (args, name) in [
            (
                &b"/app/bin/wine\0C:\\Program Files\\N\\n.exe\0-x\0"[..],
                Some("n.exe"),
            ),
            (
                b"/app/bin/wine-preloader\0/app/bin/wine\0d:\\r\xc3\xa4kna.exe\0",
                Some("r\u{e4}kna.exe"),
            ),
            (
                b"/app/bin/wine\0C:\\Windows\\system32\\start.exe\0C:\\a.exe\0",
                None,
            ),
            (b"/app/bin/wine\0start\0/unix\0/home/a.exe\0", None),
            (b"/usr/bin/sh\0-c\0echo\0C:\\a.exe\0", None),
            (b"/app/bin/wine\0C:\\\0", None),
            (b"C:\\\xff.exe\0", None),
            (b"", None),
        ] {
            assert_eq!(program_name(args), name);
        }
    }

    #[test]
    fn what_is_not_ours_stays() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        files
            .create_link(home, PREFIX.as_bytes(), b"/elsewhere")
            .unwrap();
        assert!(prepare(&mut files, &NIGHT, b"a font").is_err());
        files.remove(home, PREFIX.as_bytes()).unwrap();
        let prefix = files
            .create(home, PREFIX.as_bytes(), Kind::Folder, 0o755)
            .unwrap();
        for own in [&b"REGEDIT4\n"[..], b"WINE REGISTRY Version 2\n\xff"] {
            replace(&mut files, prefix, REGISTRY, own).unwrap();
            prepare(&mut files, &NIGHT, b"a font").unwrap();
            assert_eq!(find(&mut files, "home/.wine/user.reg").unwrap(), own);
        }
    }

    /// With a Wine that writes down where it is and what it is asked, and a server that ends after the third program and the one that a
    /// shortcut names, which goes on when all three are done. Wine's desktop ends the first time before it is ready (DOS-322).
    #[test]
    fn the_desktop_starts_several_programs() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let name = format!("toren-wine-{}", std::process::id());
        let home = std::env::temp_dir().join(&name);
        let copies = home.join(".wine/drive_c/downloads");
        for folder in ["1", "2"] {
            std::fs::create_dir_all(copies.join(folder)).unwrap();
        }
        std::fs::create_dir(home.join(".wine/dosdevices")).unwrap();
        std::fs::write(home.join(".wine/toren-version"), "v1\n").unwrap();
        for (name, script) in [
            (
                "wine",
                "case $1 in\ncmd) echo up; cat; echo held >> $HOME/log ;;\nstart) [ -e $HOME/driver ] || echo early >> $HOME/log; echo \"${PWD##*/}: $*\" >> $HOME/log; cat ;;\nreg) [ -e $HOME/driver ] ;;\n*explorer.exe) echo >> $HOME/desktops; [ $(wc -l < $HOME/desktops) = 1 ] || : > $HOME/driver ;;\nesac",
            ),
            (
                "wineserver",
                "until [ $(wc -l < $HOME/log) = 5 ]; do sleep 0.02; done",
            ),
            ("sleep", "exec /bin/sleep 0.02"),
        ] {
            let path = home.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (number, line) in [
            (
                "1",
                "/usr/bin/sh\0-c\0a.exe | wine cmd /c 'echo up & pause'",
            ),
            ("2", "C:\\windows\\system32\\services.exe\0"),
            (
                "10",
                "/app/bin/wine\0C:\\windows\\system32\\winedevice.exe\0",
            ),
            ("3", "/app/bin/wineserver\0"),
            ("4", ""),
            (
                "5",
                "/app/bin/wine\0C:\\Late\\start.exe\0C:\\windows\\win.ini\0",
            ),
            ("6", "C:\\windows\\syswow64\\msiexec.exe\0/i\0C:\\a.msi\0"),
            ("7", "C:\\windows\\system32\\lsass.exe\0"),
            ("9", "start.exe\0/exec\0cmd\0/c\0\0\0\0"),
            ("8", "C:\\windows\\system32\\msiexec.exe\0/V\0"),
        ] {
            let folder = home.join("proc").join(number);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("cmdline"), line).unwrap();
        }
        let args = arguments(&[WINE, b"own", b"v1"], true, false);
        let args = args.iter().map(|arg| {
            let arg = core::str::from_utf8(arg).unwrap();
            arg.replace("/proc/", "$HOME/proc/")
        });
        let mut shell = std::process::Command::new("/bin/sh")
            .args(args.skip(1))
            .env("HOME", &home)
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .env("TMPDIR", &home)
            .current_dir(&home)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let at = copies.display();
        let mut lines = shell.stdin.take().unwrap();
        writeln!(lines, "{at}/1/räkna ut.exe\n{at}/b.lnk\n{at}/2/a.msi").unwrap();
        let log = home.join("log");
        let lines_in = |log: &std::path::Path| {
            let log = std::fs::read_to_string(log).unwrap_or_default();
            log.lines().count()
        };
        while lines_in(&log) < 3 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for late in ["proc/5", "proc/6"] {
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert_eq!(lines_in(&log), 3, "{late} still uses the desktop");
            std::fs::remove_dir_all(home.join(late)).unwrap();
        }
        let mut log = std::fs::OpenOptions::new().append(true).open(log).unwrap();
        writeln!(log, "late").unwrap();
        // `lines` stays open, as more could come.
        assert!(shell.wait().unwrap().success());
        let said = std::fs::read_to_string(home.join("log")).unwrap();
        let mut said: Vec<_> = said.lines().collect();
        assert_eq!(
            said.pop(),
            Some("held"),
            "the desktop was in use to the end"
        );
        assert_eq!(said.pop(), Some("late"));
        said.sort_unstable();
        assert_eq!(
            said,
            [
                format!("1: start /wait /unix {at}/1/räkna ut.exe"),
                format!("2: start /wait /unix {at}/2/a.msi"),
                format!("downloads: start /wait /unix {at}/b.lnk"),
            ]
        );
        let desktops = std::fs::read_to_string(home.join("desktops")).unwrap();
        assert_eq!(desktops.lines().count(), 2);
        let parts = std::fs::read_link(home.join(".wine/dosdevices/w:")).unwrap();
        assert_eq!(parts.as_os_str(), "/app/share/wine");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_font_is_in_the_list_once() {
        let font = core::str::from_utf8(FONT_FILE).unwrap();
        let line = format!("\"{FONT_NAME} (TrueType)\"=\"{font}\"\n");
        let name = format!("toren-wine-font-{}", std::process::id());
        let home = std::env::temp_dir().join(name);
        std::fs::create_dir_all(home.join(".wine")).unwrap();
        let registry = home.join(".wine/system.reg");
        let run = || {
            let script = [LIST_FONT, "list_font"].concat();
            let mut shell = std::process::Command::new("/bin/sh");
            let status = shell.args(["-ec", &script]).env("HOME", &home).status();
            assert!(status.unwrap().success());
        };
        // There is no `C:` yet.
        run();
        assert!(!registry.exists());
        let key = r"[Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts] 17";
        let before = format!("WINE REGISTRY Version 2\n\n[A\\\\Fonts] 1\n\n{key}\n#time=1d\n");
        let after = "\"Tahoma\"=\"tahoma.ttf\"\n\n[B] 1\n#time=1e\n";
        std::fs::write(&registry, format!("{before}{after}")).unwrap();
        for _ in 0..2 {
            run();
            let now = std::fs::read_to_string(&registry).unwrap();
            assert_eq!(now, format!("{before}{line}{after}"));
        }
        std::fs::remove_dir_all(home).unwrap();
        // Every start does it, before the first Windows program but after Wine is up to date.
        for (args, is_desktop) in [(&[WINE, b"own", b"v1"][..], true), (&[WINE], false)] {
            let script = String::from_utf8(arguments(args, is_desktop, false)[2].clone()).unwrap();
            assert!(script.contains(LIST_FONT) && script.contains("\nlist_font\n"));
        }
    }

    #[test]
    fn words() {
        let word: String = NIGHT.to_bytes().map(|b| alloc::format!("{b:02x}")).concat();
        assert_eq!(colours(&word), Some(NIGHT));
        for bad in ["-", "", &word[1..], &word[2..], &word.replace("10", "+1")] {
            assert_eq!(colours(bad), None, "{bad}");
        }
        let args = arguments(&[WINE, b"a.exe", b"-x"], false, false);
        assert_eq!(args[3..], [&b"wine"[..], b"a.exe", b"-x"]);
        let new: &[&[u8]] = &[WINE, NEW, b"v1"];
        assert!(makes_windows(new) && !makes_windows(&[WINE]) && !makes_windows(&[WINE, b"own"]));
        assert_eq!(arguments(new, true, false)[3..], [&b"wine"[..], b"v1"]);
    }
}

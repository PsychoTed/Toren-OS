// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an installed app (ADR-0065) finds besides its own files in `/app`, its runtime in `/usr` and its data in `/home`:
//! the names that programs for Linux expect in `/`, and the environment.
//!
//! `/` is a folder of the app's own, for what can be made again. It is made here, each time the app starts, so that a
//! newer runtime shows too.

use alloc::vec::Vec;
use linux_image::places::RUNTIME;
use toren_linux::{Files, HostError, Kind, Node};

/// Settings of the whole system: here, and in the runtime.
const SETTINGS: &[u8] = b"etc";
/// The same user as in every process here (`USER`). D-Bus refuses a user that it finds no name for.
const PASSWD: &[u8] =
    b"user:x:1000:1000:user:/home:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/false\n";
const GROUP: &[u8] = b"user:x:1000:\nnogroup:x:65534:\n";
const MACHINE: &[u8] = b"machine-id";
/// Where Flatpak says what an app may see of the computer: a name in `/run`, which is only memory, and the folder of the
/// app's own that it is a link to.
pub const FROM_COMPUTER: (&[u8], &[u8]) = (b"host", b"/etc/host");
/// Which fonts of the computer an app may see: `font-dirs.xml` there. The runtimes' settings for fonts ask for it.
const FONTS: &[u8] = b"<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig/>\n";

/// As Flatpak has it for its apps, and what the runtimes of GNOME, KDE and freedesktop.org ask for (`[Environment]` in what
/// they say about themselves). Without a graphics card GTK is faster when it draws by itself, and without a settings
/// service it has to keep them in memory.
pub const ENVIRONMENT: &[&[u8]] = &[
    b"PATH=/app/bin:/usr/bin",
    b"HOME=/home",
    b"XDG_CONFIG_HOME=/home/.config",
    b"XDG_DATA_HOME=/home/.local/share",
    b"XDG_STATE_HOME=/home/.local/state",
    b"XDG_CACHE_HOME=/var/cache",
    b"XDG_CONFIG_DIRS=/app/etc/xdg:/etc/xdg",
    b"XDG_DATA_DIRS=/app/share:/usr/share:/usr/share/runtime/share",
    b"LD_LIBRARY_PATH=/app/lib",
    b"GI_TYPELIB_PATH=/app/lib/girepository-1.0",
    b"GST_PLUGIN_SYSTEM_PATH=/app/lib/gstreamer-1.0:/usr/lib/extensions/gstreamer-1.0:/usr/lib/x86_64-linux-gnu/gstreamer-1.0",
    b"QT_PLUGIN_PATH=/app/lib/plugins:/usr/share/runtime/lib/plugins",
    b"QML2_IMPORT_PATH=/app/lib/qml",
    b"QT_QPA_PLATFORM=wayland",
    // `BUS`. A bus of the app's own, which only its processes reach.
    b"DBUS_SESSION_BUS_ADDRESS=unix:path=/run/flatpak/bus",
    // To ask Toren's file dialog, at the portal on that bus: GTK 3, GTK 4 and Qt.
    b"GTK_USE_PORTAL=1",
    b"GDK_DEBUG=portals",
    b"QT_QPA_PLATFORMTHEME=xdgdesktopportal",
    b"GSK_RENDERER=cairo",
    b"GSETTINGS_BACKEND=memory",
    b"LANG=C.UTF-8",
    b"TERM=ansi",
];

/// Make what is missing in `/`. `random` is for the number of this machine, which is another one for each app, so that they
/// cannot tell that they are on the same.
pub fn prepare(files: &mut impl Files, random: [u8; 16]) -> Result<(), HostError> {
    let root = files.root();
    let links: [(&[u8], &[u8]); 4] = [
        (b"bin", b"usr/bin"),
        (b"sbin", b"usr/sbin"),
        (b"lib", b"usr/lib"),
        (b"lib64", b"usr/lib64"),
    ];
    for (name, target) in links {
        if files.lookup(root, name).is_err() {
            files.create_link(root, name, target)?;
        }
    }
    folder(files, root, b"tmp", 0o1777)?;
    let var = folder(files, root, b"var", 0o755)?;
    folder(files, var, b"cache", 0o755)?;
    let etc = folder(files, root, SETTINGS, 0o755)?;
    let hex = |half: u8| b"0123456789abcdef"[usize::from(half)];
    let mut machine: Vec<u8> = random
        .iter()
        .flat_map(|byte| [hex(byte >> 4), hex(byte & 15)])
        .collect();
    machine.push(b'\n');
    let host = folder(files, etc, FROM_COMPUTER.0, 0o755)?;
    let texts: [(Node, &[u8], &[u8]); 4] = [
        (etc, b"passwd", PASSWD),
        (etc, b"group", GROUP),
        (etc, MACHINE, &machine),
        (host, b"font-dirs.xml", FONTS),
    ];
    for (folder, name, text) in texts {
        // Without the text it was not finished.
        let file = match files.lookup(folder, name) {
            Ok((_, about)) if about.size > 0 || about.kind != Kind::File => continue,
            Ok((file, _)) => file,
            Err(_) => files.create(folder, name, Kind::File, 0o644)?,
        };
        files.write_file(file, 0, text)?;
    }
    let runtime = files.lookup(root, RUNTIME.as_bytes())?.0;
    let shared = match files.lookup(runtime, SETTINGS) {
        Ok((shared, _)) => files.list(shared)?,
        Err(_) => Vec::new(),
    };
    let own: Vec<_> = files.list(etc)?.into_iter().map(|e| e.name).collect();
    for entry in shared.into_iter().filter(|e| !own.contains(&e.name)) {
        let target = [b"/usr/etc/", &entry.name[..]].concat();
        files.create_link(etc, &entry.name, &target)?;
    }
    Ok(())
}

fn folder(
    files: &mut impl Files,
    above: Node,
    name: &[u8],
    permissions: u16,
) -> Result<Node, HostError> {
    match files.lookup(above, name) {
        Ok((node, _)) => Ok(node),
        Err(_) => files.create(above, name, Kind::Folder, permissions),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use linux_image::places::{APP, HOME};
    use toren_linux::ram::Tree;

    fn text(files: &mut Tree, folder: Node, name: &[u8]) -> Vec<u8> {
        let (file, about) = files.lookup(folder, name).unwrap();
        let mut text = vec![0; about.size as usize];
        files.read_file(file, 0, &mut text).unwrap();
        text
    }

    #[test]
    fn an_app_finds_what_it_expects() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let usr = files.create(root, b"usr", Kind::Folder, 0o755).unwrap();
        let shared = files.create(usr, b"etc", Kind::Folder, 0o755).unwrap();
        for name in [&b"fonts"[..], b"passwd"] {
            files.create(shared, name, Kind::Folder, 0o755).unwrap();
        }
        prepare(&mut files, [0x5a; 16]).unwrap();
        let etc = files.lookup(root, b"etc").unwrap().0;
        let fonts = files.lookup(etc, b"fonts").unwrap().0;
        assert_eq!(files.read_link(fonts).unwrap(), b"/usr/etc/fonts");
        assert_eq!(text(&mut files, etc, b"passwd"), PASSWD);
        let machine = [&b"5a".repeat(16)[..], b"\n"].concat();
        assert_eq!(text(&mut files, etc, MACHINE), machine);

        // `/run/host` leads there.
        let folder = FROM_COMPUTER.1.strip_prefix(b"/etc/").unwrap();
        let folder = files.lookup(etc, folder).unwrap().0;
        assert_eq!(text(&mut files, folder, b"font-dirs.xml"), FONTS);

        // The next time there is a newer runtime, and what the app has changed stays.
        let group = files.lookup(etc, b"group").unwrap().0;
        files.set_size(group, 0).unwrap();
        files.create(shared, b"new", Kind::File, 0o644).unwrap();
        prepare(&mut files, [1; 16]).unwrap();
        assert_eq!(text(&mut files, etc, MACHINE), machine);
        assert_eq!(text(&mut files, etc, b"group"), GROUP);
        assert!(files.lookup(etc, b"new").is_ok());
        assert_eq!(files.list(etc).unwrap().len(), 6);
    }

    #[test]
    fn a_folder_of_the_user_is_the_home() {
        let line = [b"HOME=/", HOME.as_bytes()].concat();
        assert!(ENVIRONMENT.contains(&&line[..]));
        let path = [
            b"PATH=/",
            APP.as_bytes(),
            b"/bin:/",
            RUNTIME.as_bytes(),
            b"/bin",
        ]
        .concat();
        assert!(ENVIRONMENT.contains(&&path[..]));
        assert!(PASSWD.starts_with(b"user:x:1000:1000:user:/home:"));
    }
}

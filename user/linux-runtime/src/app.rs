// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an installed app (ADR-0065) finds besides its own files in `/app`, its runtime in `/usr` and its data in `/home`:
//! the names that programs for Linux expect in `/`, and the environment.
//!
//! `/` is a folder of the app's own, for what can be made again. It is made here, each time the app starts, so that a
//! newer runtime shows too.

use alloc::vec;
use alloc::vec::Vec;
use linux_image::places::{APP, DOWNLOADS, GRAPHICS, HOME, LOG, RUNTIME, USER};
use toren_linux::{Files, HostError, Kind, Node};

/// Settings of the whole system: here, and in the runtime.
const SETTINGS: &[u8] = b"etc";
/// Where programs save what they fetch: a folder in the home, and the place that it is a link to.
pub const FETCHED: (&[u8], &[u8]) = (b"Downloads", b"/downloads");
/// The user's folders by the names that programs know them by, for an app that can have all files: in its home, links to those in
/// [`USER`]. Not the one for what it fetches.
const USERS: [(&[u8], &[u8]); 5] = [
    (b"Desktop", b"DESKTOP"),
    (b"Documents", b"DOCUMENTS"),
    (b"Music", b"MUSIC"),
    (b"Pictures", b"PICTURES"),
    (b"Videos", b"VIDEOS"),
];
/// Where programs read which folder is for what. Without the file GLib knows only the first, and Firefox saves in a folder that
/// it makes in the home, with a name in the user's language, where nobody finds it.
const USERS_LIST: &[u8] = b"user-dirs.dirs";

/// The same user as in every process here (`USER`). D-Bus refuses a user that it finds no name for.
const PASSWD: &[u8] =
    b"user:x:1000:1000:user:/home:/bin/sh\nnobody:x:65534:65534:nobody:/:/bin/false\n";
const GROUP: &[u8] = b"user:x:1000:\nnogroup:x:65534:\n";
/// This computer by the names that it has for programs (`uname`). Without it a program that looks up its own name asks the
/// network for it, and stands still when nobody answers there.
const HOSTS: &[u8] = b"127.0.0.1 localhost toren\n";
const MACHINE: &[u8] = b"machine-id";
/// Where Flatpak says what an app may see of the computer: a name in `/run`, which is only memory, and the folder of the
/// app's own that it is a link to.
pub const FROM_COMPUTER: (&[u8], &[u8]) = (b"host", b"/etc/host");
/// Which fonts of the computer an app may see: `font-dirs.xml` there. The runtimes' settings for fonts ask for it.
const FONTS: &[u8] = b"<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig/>\n";

/// In `share/applications` in [`FROM_COMPUTER`]: that Toren opens files of all kinds, when a program asks GLib for somebody else who does
/// (`toren_bus::portal::HANDLER`, on the app's bus). Last in `XDG_DATA_DIRS`, so what the app itself opens comes before. GLib finds nothing by
/// "all kinds", and has to be told each: what people download, and `octet-stream` for what nobody knows.
const OPENER: [(&[u8], &[u8]); 2] = [
    (
        b"org.toren.Open.desktop",
        b"[Desktop Entry]\nType=Application\nName=Toren\nNoDisplay=true\nDBusActivatable=true\nExec=false %U\n",
    ),
    (b"mimeinfo.cache", KINDS),
];
const KINDS: &[u8] =
    b"[MIME Cache]\n\
      application/epub+zip=org.toren.Open.desktop;\n\
      application/gzip=org.toren.Open.desktop;\n\
      application/json=org.toren.Open.desktop;\n\
      application/msword=org.toren.Open.desktop;\n\
      application/octet-stream=org.toren.Open.desktop;\n\
      application/pdf=org.toren.Open.desktop;\n\
      application/postscript=org.toren.Open.desktop;\n\
      application/rtf=org.toren.Open.desktop;\n\
      application/vnd.microsoft.portable-executable=org.toren.Open.desktop;\n\
      application/vnd.ms-excel=org.toren.Open.desktop;\n\
      application/vnd.ms-powerpoint=org.toren.Open.desktop;\n\
      application/vnd.oasis.opendocument.presentation=org.toren.Open.desktop;\n\
      application/vnd.oasis.opendocument.spreadsheet=org.toren.Open.desktop;\n\
      application/vnd.oasis.opendocument.text=org.toren.Open.desktop;\n\
      application/vnd.openxmlformats-officedocument.presentationml.presentation=org.toren.Open.desktop;\n\
      application/vnd.openxmlformats-officedocument.spreadsheetml.sheet=org.toren.Open.desktop;\n\
      application/vnd.openxmlformats-officedocument.wordprocessingml.document=org.toren.Open.desktop;\n\
      application/vnd.rar=org.toren.Open.desktop;\n\
      application/x-7z-compressed=org.toren.Open.desktop;\n\
      application/x-bittorrent=org.toren.Open.desktop;\n\
      application/x-compressed-tar=org.toren.Open.desktop;\n\
      application/x-dosexec=org.toren.Open.desktop;\n\
      application/x-ms-dos-executable=org.toren.Open.desktop;\n\
      application/x-msdos-program=org.toren.Open.desktop;\n\
      application/x-msdownload=org.toren.Open.desktop;\n\
      application/x-msi=org.toren.Open.desktop;\n\
      application/x-rar=org.toren.Open.desktop;\n\
      application/x-tar=org.toren.Open.desktop;\n\
      application/x-xz-compressed-tar=org.toren.Open.desktop;\n\
      application/xml=org.toren.Open.desktop;\n\
      application/zip=org.toren.Open.desktop;\n\
      audio/aac=org.toren.Open.desktop;\n\
      audio/flac=org.toren.Open.desktop;\n\
      audio/mp4=org.toren.Open.desktop;\n\
      audio/mpeg=org.toren.Open.desktop;\n\
      audio/ogg=org.toren.Open.desktop;\n\
      audio/opus=org.toren.Open.desktop;\n\
      audio/wav=org.toren.Open.desktop;\n\
      audio/x-wav=org.toren.Open.desktop;\n\
      image/avif=org.toren.Open.desktop;\n\
      image/bmp=org.toren.Open.desktop;\n\
      image/gif=org.toren.Open.desktop;\n\
      image/jpeg=org.toren.Open.desktop;\n\
      image/png=org.toren.Open.desktop;\n\
      image/svg+xml=org.toren.Open.desktop;\n\
      image/tiff=org.toren.Open.desktop;\n\
      image/webp=org.toren.Open.desktop;\n\
      text/csv=org.toren.Open.desktop;\n\
      text/html=org.toren.Open.desktop;\n\
      text/markdown=org.toren.Open.desktop;\n\
      text/plain=org.toren.Open.desktop;\n\
      video/mp4=org.toren.Open.desktop;\n\
      video/mpeg=org.toren.Open.desktop;\n\
      video/ogg=org.toren.Open.desktop;\n\
      video/webm=org.toren.Open.desktop;\n\
      video/x-matroska=org.toren.Open.desktop;\n\
      video/x-msvideo=org.toren.Open.desktop;\n";

/// The most that is kept of what an app writes: some say the same again and again.
const LONGEST_LOG: u64 = 256 << 10;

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
    b"XDG_DATA_DIRS=/app/share:/usr/share:/usr/share/runtime/share:/etc/host/share",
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
    b"TERM=ansi",
];

/// What draws in an app with [`GRAPHICS`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Drawing {
    Card,
    Processor,
}

/// What [`ENVIRONMENT`] has instead, and what comes to it, for an app with [`GRAPHICS`]: where the programs that draw are (Mesa), which say
/// themselves that they are in the runtime.
const WITH_DRIVER: [&[u8]; 6] = [
    b"LD_LIBRARY_PATH=/app/lib:/graphics/lib",
    b"__EGL_VENDOR_LIBRARY_FILENAMES=/graphics/glvnd/egl_vendor.d/50_mesa.json",
    b"LIBGL_DRIVERS_PATH=/graphics/lib/dri",
    b"GBM_BACKENDS_PATH=/graphics/lib/gbm",
    b"DRIRC_CONFIGDIR=/graphics/share/drirc.d",
    b"VK_DRIVER_FILES=/etc/host/graphics.json",
];
/// And with the graphics card. OpenGL goes over Vulkan (Zink), which is what the graphics guest understands. Mesa would take the processor
/// instead if it was not told, and its thread of its own for showing windows ends the app now and then when a window closes.
const WITH_CARD: [&[u8]; 3] = [
    b"MESA_LOADER_DRIVER_OVERRIDE=zink",
    b"VN_PERF=no_async_present",
    // GTK chooses, and takes the card.
    b"GSK_RENDERER=",
];
/// Without it, Mesa looks for a card first, and says that it finds none.
const WITH_PROCESSOR: [&[u8]; 1] = [b"LIBGL_ALWAYS_SOFTWARE=true"];

impl Drawing {
    fn environment(self) -> impl Iterator<Item = &'static [u8]> + Clone {
        let own = match self {
            Self::Card => &WITH_CARD[..],
            Self::Processor => &WITH_PROCESSOR,
        };
        WITH_DRIVER.iter().chain(own).copied()
    }

    /// What Vulkan's own library reads about the driver, in [`DRIVERS`].
    fn driver(self) -> &'static [u8] {
        match self {
            Self::Card => b"virtio_icd.x86_64.json",
            Self::Processor => b"lvp_icd.x86_64.json",
        }
    }
}

/// The folder for that among Mesa's files, where `vulkan` beside `lib` is only a link, and the file for the app.
const DRIVERS: [&[u8]; 4] = [GRAPHICS.as_bytes(), b"lib", b"vulkan", b"icd.d"];
const OWN_DRIVER: &[u8] = b"graphics.json";

/// Before the app's id. Scripts that start apps from Flathub ask for it, and some do not find the app's files without it.
pub const ID: &[u8] = b"FLATPAK_ID=";
/// The folder in `/run` where Flatpak has a folder for each app, with its id. Some keep passing files there.
pub const OWN_RUN: &[u8] = b"app";

/// The texts in the programs themselves, with letters of all languages.
pub const NO_LANGUAGE: &[u8] = b"LANG=C.UTF-8";
/// What programs call a language, by its code: the country says how dates and numbers are written.
const LANGUAGES: [(&str, &[u8]); 3] = [
    ("de", b"LANG=de_DE.UTF-8"),
    ("fr", b"LANG=fr_FR.UTF-8"),
    ("sv", b"LANG=sv_SE.UTF-8"),
];

/// The line for the environment that says the user's language, if the runtime has it. The app library fetches it into this
/// folder. Without it the C library would not take the line, and then know no letters but the English ones.
pub fn locale(files: &mut impl Files, language: &str) -> Option<&'static [u8]> {
    let (code, line) = LANGUAGES.into_iter().find(|(code, _)| *code == language)?;
    let name = line.strip_prefix(b"LANG=")?.strip_suffix(b".UTF-8")?;
    let own = [name, b".utf8"].concat();
    let mut folder = files.root();
    for part in [
        RUNTIME.as_bytes(),
        b"share",
        b"runtime",
        b"locale",
        code.as_bytes(),
        b"lib",
        &own,
        b"LC_CTYPE",
    ] {
        folder = files.lookup(folder, part).ok()?.0;
    }
    Some(line)
}

/// The most of an app's entry for menus that is read. Those of browsers are long: they say everything in all languages.
const LONGEST_ENTRY: u64 = 256 << 10;

/// Whether an app shows web pages or other things that strangers send, which would know the computer again by its processors and
/// memory (ADR-0068). `id` is the app's. Its entry for menus says what it is: Flathub asks every app with windows for one, and
/// the app cannot change it. One that has none, or no id, counts as such an app.
pub fn shows_pages(files: &mut impl Files, id: Option<&[u8]>) -> bool {
    let entry = id.and_then(|id| {
        let mut at = files.root();
        for part in [APP.as_bytes(), b"share", b"applications"] {
            at = files.lookup(at, part).ok()?.0;
        }
        let (file, about) = files.lookup(at, &[id, b".desktop"].concat()).ok()?;
        if about.kind != Kind::File || about.size > LONGEST_ENTRY {
            return None;
        }
        let mut text = vec![0; about.size as usize];
        let len = files.read_file(file, 0, &mut text).ok()?;
        text.truncate(len);
        Some(text)
    });
    entry.is_none_or(|entry| is_for_pages(&entry))
}

fn is_for_pages(entry: &[u8]) -> bool {
    let of = |key: &[u8]| {
        // Only the first part is about the app itself.
        let lines = entry.split(|byte| *byte == b'\n');
        let mut own = lines
            .skip_while(|line| line.trim_ascii() != b"[Desktop Entry]")
            .skip(1);
        let mut own = own.by_ref().take_while(|line| !line.starts_with(b"["));
        let value = own.find_map(|line| {
            let (name, value) =
                line.split_at_checked(line.iter().position(|byte| *byte == b'=')?)?;
            (name.trim_ascii() == key).then(|| &value[1..])
        });
        value.map(|value| value.split(|byte| *byte == b';').map(<[u8]>::trim_ascii))
    };
    let Some(kinds) = of(b"Categories") else {
        return true;
    };
    let kinds: Vec<_> = kinds.collect();
    let is = |kind: &[u8]| kinds.contains(&kind);
    // Browsers, mail, news and chats are all `Network`, and so are some games.
    let opens = of(b"MimeType").is_some_and(|mut types| {
        types.any(|of| {
            [
                &b"text/html"[..],
                b"x-scheme-handler/http",
                b"x-scheme-handler/https",
            ]
            .contains(&of)
        })
    });
    is(b"WebBrowser")
        || is(b"Email")
        || opens && !is(b"Development")
        || is(b"Network") && !is(b"Game")
}

/// Make what is missing in `/`. `random` is for the number of this machine, which is another one for each app, so that they
/// cannot tell that they are on the same. `has_users`: [`USER`] is there, which may be closed now.
pub fn prepare(files: &mut impl Files, random: [u8; 16], has_users: bool) -> Result<(), HostError> {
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
    let texts: [(Node, &[u8], &[u8]); 5] = [
        (etc, b"passwd", PASSWD),
        (etc, b"group", GROUP),
        (etc, b"hosts", HOSTS),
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
    let shared = folder(files, host, b"share", 0o755)?;
    let shared = folder(files, shared, b"applications", 0o755)?;
    for (name, text) in OPENER {
        let file = match files.lookup(shared, name) {
            // A newer Toren can say more.
            Ok((_, about)) if about.size == text.len() as u64 => continue,
            Ok((file, _)) => {
                files.set_size(file, 0)?;
                file
            }
            Err(_) => files.create(shared, name, Kind::File, 0o644)?,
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
    own_folders(files)?;
    downloads(files)?;
    users(files, has_users)
}

/// The environment of an app. With `drawing`, [`GRAPHICS`] is there, and it was [prepared](prepare_driver) for that.
pub fn environment(drawing: Option<Drawing>) -> Vec<&'static [u8]> {
    let name = |line: &[u8]| line.split(|byte| *byte == b'=').next().map(<[u8]>::to_vec);
    let mut env = Vec::from(ENVIRONMENT);
    if let Some(drawing) = drawing {
        let mut all = drawing.environment();
        env.retain(|line| all.clone().all(|own| name(own) != name(line)));
        env.extend(all.by_ref().filter(|line| !line.ends_with(b"=")));
    }
    env
}

/// Say where the driver for Vulkan is, at each start: a newer one can say something else.
pub fn prepare_driver(files: &mut impl Files, drawing: Drawing) -> Result<(), HostError> {
    let root = files.root();
    let mut at = (root, 0);
    for name in DRIVERS.into_iter().chain([drawing.driver()]) {
        let (node, about) = files.lookup(at.0, name)?;
        at = (node, about.size);
    }
    let mut text = vec![0; usize::try_from(at.1.min(4096)).map_err(|_| HostError::Io)?];
    let len = files.read_file(at.0, 0, &mut text)?;
    text.truncate(len);
    let text = driver_at(&text).ok_or(HostError::Io)?;
    let etc = folder(files, root, SETTINGS, 0o755)?;
    let host = folder(files, etc, FROM_COMPUTER.0, 0o755)?;
    let own = match files.lookup(host, OWN_DRIVER) {
        Ok((own, _)) => {
            files.set_size(own, 0)?;
            own
        }
        Err(_) => files.create(host, OWN_DRIVER, Kind::File, 0o644)?,
    };
    files.write_file(own, 0, &text).map(drop)
}

/// `about` with the driver's library in [`GRAPHICS`] instead of where it says that it is.
fn driver_at(about: &[u8]) -> Option<Vec<u8>> {
    const KEY: &str = "\"library_path\"";
    let about = core::str::from_utf8(about).ok()?;
    let (before, rest) = about.split_once(KEY)?;
    let (between, rest) = rest.split_once('"')?;
    let (path, after) = rest.split_once('"')?;
    let name = path.rsplit('/').next()?;
    let parts = [before, KEY, between, "\"/graphics/lib/", name, "\"", after];
    Some(parts.concat().into_bytes())
}

/// The ways from the app's home to the user's folders. What the app has made there itself stays.
fn users(files: &mut impl Files, has_users: bool) -> Result<(), HostError> {
    let root = files.root();
    let Ok((home, _)) = files.lookup(root, HOME.as_bytes()) else {
        return Ok(());
    };
    for (name, _) in USERS {
        let target = [b"/", USER.as_bytes(), b"/", name].concat();
        match files.lookup(home, name) {
            Err(_) if has_users => files.create_link(home, name, &target).map(drop)?,
            // The app no longer asks for them.
            Ok((link, about)) if !has_users && about.kind == Kind::Link => {
                if files.read_link(link)? == target {
                    files.remove(home, name)?;
                }
            }
            _ => {}
        }
    }
    list_users(files, home, has_users)
}

/// Write [`USERS_LIST`], with all folders or only the one for what the app fetches. What the app or the user has written there stays.
fn list_users(files: &mut impl Files, home: Node, has_users: bool) -> Result<(), HostError> {
    let has_fetched = files.lookup(home, FETCHED.0).is_ok();
    let Ok((settings, _)) = files.lookup(home, b".config") else {
        return Ok(());
    };
    let line =
        |(name, what): (&[u8], &[u8])| [b"XDG_", what, b"_DIR=\"$HOME/", name, b"\"\n"].concat();
    let fetched = line((FETCHED.0, b"DOWNLOAD"));
    let text = match has_users {
        true => {
            let users = USERS.into_iter().flat_map(line);
            users.chain(fetched.iter().copied()).collect()
        }
        false if has_fetched => fetched.clone(),
        false => return Ok(()),
    };
    let file = match files.lookup(settings, USERS_LIST) {
        // The short one is from before the app asked for all files, and an empty one was not finished.
        Ok((file, about)) if about.size == 0 || has_users && about.size == fetched.len() as u64 => {
            let mut old = vec![0; about.size as usize];
            let len = files.read_file(file, 0, &mut old)?;
            if len > 0 && old != fetched {
                return Ok(());
            }
            file
        }
        Ok(_) => return Ok(()),
        Err(_) => files.create(settings, USERS_LIST, Kind::File, 0o644)?,
    };
    files.write_file(file, 0, &text).map(drop)
}

/// Begin a new [`LOG`], for an app that writes where nobody reads. The old one shows why the last start failed until then.
pub fn begin_log(files: &mut impl Files) -> Result<(), HostError> {
    let [folders @ .., name] = LOG;
    let mut at = files.root();
    for name in folders {
        at = folder(files, at, name.as_bytes(), 0o755)?;
    }
    match files.lookup(at, name.as_bytes()) {
        Ok((file, _)) => files.set_size(file, 0),
        Err(_) => files
            .create(at, name.as_bytes(), Kind::File, 0o644)
            .map(drop),
    }
}

/// Add to the [`LOG`], if the app has one.
pub fn log(files: &mut impl Files, text: &str) -> Result<(), HostError> {
    let mut at = files.root();
    let mut end = 0;
    for name in LOG {
        let (node, about) = files.lookup(at, name.as_bytes())?;
        (at, end) = (node, about.size);
    }
    if !text.is_empty() && end < LONGEST_LOG {
        files.append(at, text.as_bytes())?;
    }
    Ok(())
}

/// The folders of the app's own that [`ENVIRONMENT`] names. Flatpak makes them too, so some programs count on them. A
/// program that is not installed begins with an empty home.
fn own_folders(files: &mut impl Files) -> Result<(), HostError> {
    let root = files.root();
    let is_installed = files.lookup(root, APP.as_bytes()).is_ok();
    let home = files.lookup(root, HOME.as_bytes());
    let Some((home, _)) = home.ok().filter(|_| is_installed) else {
        return Ok(());
    };
    folder(files, home, b".config", 0o700)?;
    let local = folder(files, home, b".local", 0o700)?;
    folder(files, local, b"share", 0o700)?;
    folder(files, local, b"state", 0o700).map(drop)
}

/// What a program means in [`DOWNLOADS`], as a path there. Empty: the folder itself. `None`: something else.
pub fn fetched(path: &[u8]) -> Option<&[u8]> {
    let home = [b"/", HOME.as_bytes(), b"/", FETCHED.0].concat();
    let mut rest = [&home[..], FETCHED.1]
        .into_iter()
        .filter_map(|folder| path.strip_prefix(folder));
    let climbs = |rest: &[u8]| rest.split(|byte| *byte == b'/').any(|part| part == b"..");
    let rest = rest.find(|rest| (rest.is_empty() || rest.starts_with(b"/")) && !climbs(rest))?;
    let start = rest.iter().position(|byte| *byte != b'/');
    Some(&rest[start.unwrap_or(rest.len())..])
}

/// What the app fetches goes to the user's Downloads, if it has a folder there.
fn downloads(files: &mut impl Files) -> Result<(), HostError> {
    let root = files.root();
    let has_place = files.lookup(root, DOWNLOADS.as_bytes()).is_ok();
    let Ok((home, _)) = files.lookup(root, HOME.as_bytes()) else {
        return Ok(());
    };
    match files.lookup(home, FETCHED.0) {
        // The app no longer asks for it.
        Ok((_, about)) if about.kind == Kind::Link => {
            if has_place {
                return Ok(());
            }
            return files.remove(home, FETCHED.0);
        }
        // From before the app had a place. One with files in it stays, because the app may look for them there.
        Ok((_, about)) if !has_place || about.kind != Kind::Folder => return Ok(()),
        Ok(_) if files.remove(home, FETCHED.0).is_err() => return Ok(()),
        Ok(_) => {}
        Err(_) if !has_place => return Ok(()),
        Err(_) => {}
    }
    files.create_link(home, FETCHED.0, FETCHED.1).map(drop)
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
    use linux_image::places::APP;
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
        prepare(&mut files, [0x5a; 16], false).unwrap();
        let etc = files.lookup(root, b"etc").unwrap().0;
        let fonts = files.lookup(etc, b"fonts").unwrap().0;
        assert_eq!(files.read_link(fonts).unwrap(), b"/usr/etc/fonts");
        assert_eq!(text(&mut files, etc, b"passwd"), PASSWD);
        assert_eq!(text(&mut files, etc, b"hosts"), HOSTS);
        let machine = [&b"5a".repeat(16)[..], b"\n"].concat();
        assert_eq!(text(&mut files, etc, MACHINE), machine);

        // `/run/host` leads there.
        let folder = FROM_COMPUTER.1.strip_prefix(b"/etc/").unwrap();
        let folder = files.lookup(etc, folder).unwrap().0;
        assert_eq!(text(&mut files, folder, b"font-dirs.xml"), FONTS);

        // And how Toren opens files for it.
        let place = [FROM_COMPUTER.1, b"/share"].concat();
        let paths = ENVIRONMENT
            .iter()
            .find(|line| line.starts_with(b"XDG_DATA_DIRS="));
        assert!(paths.unwrap().ends_with(&[b":", &place[..]].concat()));
        let opener = files.lookup(folder, b"share").unwrap().0;
        let opener = files.lookup(opener, b"applications").unwrap().0;
        let entry = [toren_bus::portal::HANDLER.as_bytes(), b".desktop"].concat();
        let old = files.lookup(opener, &entry).unwrap().0;
        files.set_size(old, 3).unwrap();

        // The next time there is a newer runtime, and what the app has changed stays.
        let group = files.lookup(etc, b"group").unwrap().0;
        files.set_size(group, 0).unwrap();
        files.create(shared, b"new", Kind::File, 0o644).unwrap();
        prepare(&mut files, [1; 16], false).unwrap();
        assert_eq!(text(&mut files, etc, MACHINE), machine);
        assert_eq!(text(&mut files, etc, b"group"), GROUP);
        assert!(files.lookup(etc, b"new").is_ok());
        assert_eq!(text(&mut files, opener, &entry), OPENER[0].1);
        let kinds = text(&mut files, opener, b"mimeinfo.cache");
        let mut kinds = kinds
            .strip_suffix(b"\n")
            .unwrap()
            .split(|byte| *byte == b'\n');
        assert_eq!(kinds.next(), Some(&b"[MIME Cache]"[..]));
        let end = [b"=", &entry[..], b";"].concat();
        assert!(kinds.all(|line| line.contains(&b'/') && line.ends_with(&end)));
        assert_eq!(files.list(etc).unwrap().len(), 7);
    }

    #[test]
    fn an_app_finds_the_driver_that_draws_for_it() {
        let both = [Drawing::Card, Drawing::Processor];
        let mut files = Tree::new(|| 0);
        let root = files.root();
        assert!(prepare_driver(&mut files, Drawing::Card).is_err());
        let mut at = root;
        for name in DRIVERS {
            at = files.create(at, name, Kind::Folder, 0o755).unwrap();
        }
        // As Mesa has it.
        let theirs = |of: Drawing| {
            let name = str::from_utf8(of.driver()).unwrap();
            let name = name.strip_suffix("_icd.x86_64.json").unwrap();
            format!(
                "{{\n    \"ICD\": {{\n        \"api_version\": \"1.4.335\",\n        \"library_arch\": \"64\",\n        \"library_path\": \"/usr/lib/x86_64-linux-gnu/GL/default/lib/libvulkan_{name}.so\"\n    }},\n    \"file_format_version\": \"1.0.1\"\n}}"
            )
        };
        for drawing in both {
            let kind = Kind::File;
            let file = files.create(at, drawing.driver(), kind, 0o644).unwrap();
            let theirs = theirs(drawing);
            files.write_file(file, 0, theirs.as_bytes()).unwrap();
        }
        for drawing in both.into_iter().chain(both) {
            let ours =
                theirs(drawing).replace("/usr/lib/x86_64-linux-gnu/GL/default/", "/graphics/");
            prepare_driver(&mut files, drawing).unwrap();
            let etc = files.lookup(root, SETTINGS).unwrap().0;
            let host = files.lookup(etc, FROM_COMPUTER.0).unwrap().0;
            assert_eq!(text(&mut files, host, OWN_DRIVER), ours.as_bytes());
        }
        assert_eq!(driver_at(b"{}"), None);
        assert_eq!(driver_at(b"\"library_path\": \"x"), None);
    }

    #[test]
    fn what_draws_changes_the_environment() {
        assert_eq!(environment(None), ENVIRONMENT);
        let of = |env: &[&'static [u8]], name: &[u8]| -> Vec<_> {
            let own = env.iter().filter(|line| line.starts_with(name));
            own.copied().collect()
        };
        for drawing in [Drawing::Card, Drawing::Processor] {
            let env = environment(Some(drawing));
            assert_eq!(of(&env, b"LD_LIBRARY_PATH="), [WITH_DRIVER[0]]);
            assert_eq!(of(&env, b"HOME="), [b"HOME=/home"]);
        }
        // GTK draws by itself without a card, also with a driver.
        let env = environment(Some(Drawing::Card));
        assert!(of(&env, b"GSK_RENDERER").is_empty());
        let len = ENVIRONMENT.len() - 1 + WITH_DRIVER.len();
        assert_eq!(env.len(), len - 1 + WITH_CARD.len() - 1);
        let env = environment(Some(Drawing::Processor));
        assert_eq!(of(&env, b"GSK_RENDERER"), of(ENVIRONMENT, b"GSK_RENDERER"));
        assert!(of(&env, b"MESA_LOADER_DRIVER_OVERRIDE").is_empty());
        assert_eq!(env.len(), len + WITH_PROCESSOR.len());

        for line in WITH_DRIVER {
            let place = line.split(|byte| *byte == b'=').nth(1).unwrap();
            if place.starts_with(b"/graphics") {
                assert_eq!(&place[1..][..GRAPHICS.len()], GRAPHICS.as_bytes());
            }
        }
        let file = [FROM_COMPUTER.1, b"/", OWN_DRIVER].concat();
        assert!(WITH_DRIVER.contains(&&[b"VK_DRIVER_FILES=", &file[..]].concat()[..]));
    }

    #[test]
    fn downloads_lead_to_the_users() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        let name = FETCHED.0;
        // Without a place it is a folder like others.
        downloads(&mut files).unwrap();
        assert!(files.lookup(home, name).is_err());
        let old = files.create(home, name, Kind::Folder, 0o755).unwrap();
        files.create(old, b"file", Kind::File, 0o644).unwrap();
        let place = [b"/", DOWNLOADS.as_bytes()].concat();
        assert_eq!(FETCHED.1, place);
        files
            .create(root, &place[1..], Kind::Folder, 0o755)
            .unwrap();
        downloads(&mut files).unwrap();
        assert_eq!(files.lookup(home, name).unwrap().1.kind, Kind::Folder);

        files.remove(old, b"file").unwrap();
        for _ in 0..2 {
            downloads(&mut files).unwrap();
            let link = files.lookup(home, name).unwrap().0;
            assert_eq!(files.read_link(link).unwrap(), FETCHED.1);
        }
        files.remove(root, &place[1..]).unwrap();
        downloads(&mut files).unwrap();
        assert!(files.lookup(home, name).is_err());
    }

    #[test]
    fn an_app_that_can_have_all_files_finds_the_users_folders() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        let settings = files.create(home, b".config", Kind::Folder, 0o700).unwrap();
        // One that the app has made itself stays.
        let own = files.create(home, b"Music", Kind::Folder, 0o755).unwrap();
        users(&mut files, false).unwrap();
        assert_eq!(files.list(home).unwrap().len(), 2);
        for _ in 0..2 {
            users(&mut files, true).unwrap();
            let link = files.lookup(home, b"Documents").unwrap().0;
            assert_eq!(files.read_link(link).unwrap(), b"/user/Documents");
            assert_eq!(files.lookup(home, b"Music").unwrap().0, own);
        }
        let list = text(&mut files, settings, USERS_LIST);
        assert!(list.starts_with(b"XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n"));
        assert!(list.ends_with(b"XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n"));
        users(&mut files, false).unwrap();
        assert_eq!(files.list(home).unwrap().len(), 2);
    }

    #[test]
    fn an_app_hears_where_downloads_go() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        let settings = files.create(home, b".config", Kind::Folder, 0o700).unwrap();
        // One that asks for no folder.
        users(&mut files, false).unwrap();
        assert!(files.list(settings).unwrap().is_empty());

        files.create_link(home, FETCHED.0, FETCHED.1).unwrap();
        // One that was not finished.
        files
            .create(settings, USERS_LIST, Kind::File, 0o644)
            .unwrap();
        let fetched = b"XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n";
        for _ in 0..2 {
            users(&mut files, false).unwrap();
            assert_eq!(text(&mut files, settings, USERS_LIST), fetched);
        }
        // Later it asks for all files.
        users(&mut files, true).unwrap();
        let list = text(&mut files, settings, USERS_LIST);
        assert!(list.starts_with(b"XDG_DESKTOP_DIR=") && list.ends_with(fetched));

        // What somebody else has written stays, also if it is as long.
        let file = files.lookup(settings, USERS_LIST).unwrap().0;
        for own in [&b"# mine\n"[..], &b"#".repeat(fetched.len())] {
            files.set_size(file, 0).unwrap();
            files.write_file(file, 0, own).unwrap();
            for has_users in [false, true] {
                users(&mut files, has_users).unwrap();
                assert_eq!(text(&mut files, settings, USERS_LIST), own);
            }
        }
    }

    #[test]
    fn the_folders_in_the_environment_are_there() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        own_folders(&mut files).unwrap();
        assert!(files.lookup(root, b"home").is_err());
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        own_folders(&mut files).unwrap();
        assert!(files.list(home).unwrap().is_empty());
        files.create(root, b"app", Kind::Folder, 0o755).unwrap();
        for _ in 0..2 {
            own_folders(&mut files).unwrap();
        }
        let named = ENVIRONMENT.iter().filter_map(|line| {
            let place = line.iter().position(|byte| *byte == b'=')? + 1;
            line[place..].strip_prefix(b"/home/")
        });
        let mut count = 0;
        for path in named {
            let mut folder = files.lookup(root, b"home").unwrap().0;
            for name in path.split(|byte| *byte == b'/') {
                folder = files.lookup(folder, name).unwrap().0;
            }
            count += 1;
        }
        assert_eq!(count, 3);
    }

    #[test]
    fn what_an_app_writes_is_kept_until_it_starts_again() {
        let mut files = Tree::new(|| 0);
        assert!(log(&mut files, "nobody asked").is_err());
        begin_log(&mut files).unwrap();
        log(&mut files, "one\n").unwrap();
        log(&mut files, "two\n").unwrap();
        let root = files.root();
        let folder = files.lookup(root, b"var").unwrap().0;
        let folder = files.lookup(folder, b"log").unwrap().0;
        assert_eq!(text(&mut files, folder, b"app.txt"), b"one\ntwo\n");
        let long = "x".repeat(LONGEST_LOG as usize);
        log(&mut files, &long).unwrap();
        log(&mut files, "more").unwrap();
        let len = files.lookup(folder, b"app.txt").unwrap().1.size;
        assert_eq!(len, LONGEST_LOG + 8);
        begin_log(&mut files).unwrap();
        assert_eq!(text(&mut files, folder, b"app.txt"), b"");
    }

    #[test]
    fn the_entry_for_menus_says_whether_an_app_shows_pages() {
        let of =
            |lines: &str| is_for_pages(format!("[Desktop Entry]\nName=App\n{lines}\n").as_bytes());
        assert!(of(
            "Categories=Network;WebBrowser;\nMimeType=text/html;x-scheme-handler/http;"
        ));
        assert!(of("Categories=Office;Email"));
        assert!(of("Categories=Network;InstantMessaging;"));
        assert!(of(
            "Categories=Utility;\nMimeType=image/png;x-scheme-handler/https"
        ));
        assert!(of("Categories=Game;WebBrowser"));
        assert!(!of("Categories=Network;Game;"));
        assert!(!of("Categories = Graphics; 3DGraphics;"));
        assert!(!of(
            "Categories=Development;TextEditor;\nMimeType=text/html;"
        ));
        // It has to say what it is, in the part that is about itself.
        assert!(of("Comment=Categories=Game;"));
        assert!(of("[Desktop Action new]\nCategories=Game;"));
        assert!(is_for_pages(b"Categories=Game;"));
        assert!(is_for_pages(b""));
    }

    #[test]
    fn an_app_without_an_entry_counts_as_one_that_shows_pages() {
        let mut files = Tree::new(|| 0);
        let mut at = files.root();
        let id = Some(&b"org.example.Game"[..]);
        assert!(shows_pages(&mut files, id));
        for name in [APP.as_bytes(), b"share", b"applications"] {
            at = files.create(at, name, Kind::Folder, 0o755).unwrap();
        }
        let name = b"org.example.Game.desktop";
        let file = files.create(at, name, Kind::File, 0o644).unwrap();
        assert!(shows_pages(&mut files, id));
        let text = b"[Desktop Entry]\nCategories=Game;\n";
        files.write_file(file, 0, text).unwrap();
        assert!(!shows_pages(&mut files, id));
        assert!(shows_pages(&mut files, Some(b"org.example.Other")));
        assert!(shows_pages(&mut files, None));
        files.set_size(file, LONGEST_ENTRY + 1).unwrap();
        assert!(shows_pages(&mut files, id));
    }

    #[test]
    fn a_language_counts_when_the_runtime_has_it() {
        let mut files = Tree::new(|| 0);
        assert_eq!(locale(&mut files, "sv"), None);
        let mut folder = files.root();
        for name in [
            &b"usr"[..],
            b"share",
            b"runtime",
            b"locale",
            b"sv",
            b"lib",
            b"sv_SE.utf8",
        ] {
            folder = files.create(folder, name, Kind::Folder, 0o755).unwrap();
        }
        assert_eq!(locale(&mut files, "sv"), None);
        files
            .create(folder, b"LC_CTYPE", Kind::File, 0o644)
            .unwrap();
        assert_eq!(locale(&mut files, "sv"), Some(&b"LANG=sv_SE.UTF-8"[..]));
        for other in ["en", "de", "xx", ""] {
            assert_eq!(locale(&mut files, other), None);
        }
    }

    #[test]
    fn what_was_fetched() {
        for path in [
            "/downloads",
            "/downloads/a/b",
            "/home/Downloads/",
            "/home/Downloads/a..b",
        ] {
            assert!(fetched(path.as_bytes()).is_some(), "{path}");
        }
        for path in [
            "",
            "/",
            "/downloads2/a",
            "/home/a",
            "/home/Downloads/../a",
            "downloads/a",
        ] {
            assert_eq!(fetched(path.as_bytes()), None, "{path}");
        }
        assert_eq!(fetched(b"/downloads/a/b"), Some(&b"a/b"[..]));
        assert_eq!(fetched(b"/home/Downloads/"), Some(&b""[..]));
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

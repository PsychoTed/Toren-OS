// SPDX-License-Identifier: MIT OR Apache-2.0

fn main() {
    raster("../../assets/logo/panel-logo.alpha", "start");
    for name in [
        "terminal",
        "calculator",
        "grid-3x3",
        "club",
        "orbit",
        "folder",
        "app-window",
        "cloud-sun",
        "activity",
        "scroll-text",
        "package",
    ] {
        raster(&format!("../../assets/dock/{name}.alpha"), name);
    }
    let apps = apps::read();
    texts::build(&apps);
    apps::generate(&apps);
    #[cfg(feature = "bundled-wallpaper")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        bundle::build();
    }
}

// Each size divides the master exactly. Average coverage before boosting
// fine strokes so the ring and arrowheads survive at desktop scale.
fn raster(source: &str, name: &str) {
    println!("cargo:rerun-if-changed={source}");
    let mask = std::fs::read(source).unwrap();
    assert_eq!(mask.len(), 240 * 240);
    let mut atlas = Vec::new();
    for size in [20, 30, 40, 60, 80] {
        let step = 240 / size;
        for y in (0..240).step_by(step) {
            for x in (0..240).step_by(step) {
                let mut sum = 0usize;
                for line in y..y + step {
                    let start = line * 240 + x;
                    sum += mask[start..start + step]
                        .iter()
                        .map(|&a| usize::from(a))
                        .sum::<usize>();
                }
                atlas.push(((sum * 3 + step * step) / (2 * step * step)).min(255) as u8);
            }
        }
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join(format!("{name}.alpha")), atlas).unwrap();
}

#[cfg(feature = "bundled-wallpaper")]
mod bundle {
    use std::{env, fs, path::Path};

    pub fn build() {
        let assets = Path::new("../../assets");
        let record = assets.join("wallpaper/toren-night.toml");
        println!("cargo:rerun-if-changed={}", record.display());
        let theme = fs::read_to_string(record).unwrap();
        let mut keys = std::collections::BTreeMap::new();
        for line in theme
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (key, value) = line.split_once('=').expect("expected key = value");
            assert!(
                keys.insert(key.trim(), value.trim()).is_none(),
                "duplicate theme key"
            );
        }
        let mut string = |key| {
            keys.remove(key).map(|value| {
                value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .expect("expected quoted theme value")
            })
        };
        let wallpaper = string("wallpaper").unwrap();
        let overlay = string("wallpaper_overlay").filter(|name| !name.is_empty());
        let anchor = match string("overlay_anchor").unwrap_or("center") {
            "center" => "Center",
            "top-left" => "TopLeft",
            "top-right" => "TopRight",
            "bottom-left" => "BottomLeft",
            "bottom-right" => "BottomRight",
            _ => panic!("invalid overlay_anchor"),
        };
        let scale: u32 = keys
            .remove("overlay_scale")
            .unwrap_or("18")
            .parse()
            .unwrap();
        assert!(
            (1..=100).contains(&scale) && keys.is_empty(),
            "invalid bundled theme"
        );
        validate_name(wallpaper);
        if let Some(overlay) = overlay {
            validate_name(overlay);
        }
        let out = env::var_os("OUT_DIR").unwrap();
        fs::write(
            Path::new(&out).join("wallpaper.rs"),
            format!("(Anchor::{anchor}, {scale})"),
        )
        .unwrap();
    }

    fn validate_name(name: &str) {
        assert!(
            name.ends_with(".png")
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        );
    }
}

/// The desktop's texts (CONTRIBUTING rule 6). The compositor has no heap,
/// so the build script reads every `i18n/*.ftl` with toren-i18n (which also
/// checks its syntax) and compiles the messages into a static table. Only
/// plain messages and the one argument `$app` are allowed here.
mod texts {
    use std::{env, fmt::Write, fs, path::Path};
    use toren_i18n::{Bundle, Value};

    /// Index order of `i18n::Language`.
    pub const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];

    pub fn build(apps: &[super::apps::App]) {
        let bundles: Vec<Bundle> = LANGUAGES
            .iter()
            .map(|language| {
                let path = format!("i18n/{language}.ftl");
                println!("cargo:rerun-if-changed={path}");
                let source = fs::read_to_string(&path).unwrap();
                Bundle::parse(language, &source).unwrap_or_else(|error| panic!("{path}: {error:?}"))
            })
            .collect();
        // The desktop's own messages, then each app's menu label from its
        // manifest (ADR-0036), all formatted per language and sorted by ID.
        let mut messages: Vec<(String, Vec<String>)> = bundles[0]
            .ids()
            .map(|id| {
                let texts = bundles
                    .iter()
                    .map(|bundle| {
                        // A missing translation falls back to English;
                        // tools/check-i18n.py rejects it in CI anyway.
                        let source = if bundle.has(id) { bundle } else { &bundles[0] };
                        // One argument exists: `$app`, an app's label
                        // (DOS-202). It compiles to U+0001, which
                        // `app_end::text` replaces at run time.
                        let mut text = String::new();
                        source.format(id, &[("app", Value::Str("\u{1}"))], &mut text);
                        assert!(!text.contains("{$"), "{id}: the desktop takes only $app");
                        assert!(
                            text.matches('\u{1}').count() <= 1,
                            "{id}: $app more than once"
                        );
                        text
                    })
                    .collect();
                (id.to_string(), texts)
            })
            .collect();
        for app in apps {
            let id = app.label_id();
            assert!(
                !messages.iter().any(|(existing, _)| *existing == id),
                "apps/{}/app.conf: {id} is already a desktop message",
                app.id
            );
            messages.push((id, app.labels.clone()));
        }
        messages.sort();
        let mut out = String::from("/// Message IDs, sorted.\npub const IDS: &[&str] = &[\n");
        for (id, _) in &messages {
            writeln!(out, "    {id:?},").unwrap();
        }
        writeln!(
            out,
            "];\n/// `TEXTS[language][index in IDS]`.\npub const TEXTS: [&[&str]; {}] = [",
            LANGUAGES.len()
        )
        .unwrap();
        for language in 0..LANGUAGES.len() {
            out.push_str("    &[\n");
            for (_, texts) in &messages {
                writeln!(out, "        {:?},", texts[language]).unwrap();
            }
            out.push_str("    ],\n");
        }
        out.push_str("];\n");
        let target = Path::new(&env::var_os("OUT_DIR").unwrap()).join("texts.rs");
        fs::write(target, out).unwrap();
    }
}

/// The installed apps (ADR-0036): one `apps/<id>/app.conf` per app, read
/// here at build time, so adding an app changes neither the kernel nor this
/// compositor's source. The kernel never sees a manifest: the compositor
/// sends it the module name and the grant bits generated below.
mod apps {
    use std::{collections::BTreeMap, env, fmt::Write, fs, path::Path};
    use toren_i18n::Bundle;

    /// The grants a manifest may ask for and their bits in a launch request
    /// (docs/ABI.md, "Session launcher"). `window` is the reason an app is
    /// launched from the desktop at all, so it must be asked for.
    /// `home` is `picker::GRANT_HOME`, which the kernel never gets.
    const GRANTS: [(&str, u32); 12] = [
        ("window", 0),
        ("settings-read", 1 << 0),
        ("keymap", 1 << 1),
        ("files", 1 << 2),
        ("files-rw", 1 << 3),
        ("theme-import", 1 << 4),
        ("logs", 1 << 5),
        ("network", 1 << 6),
        ("usage", 1 << 7),
        ("log-read", 1 << 8),
        ("packages", 1 << 9),
        ("home", 1 << 31),
    ];
    /// The one app that may ask the import worker (ADR-0043).
    const THEME_IMPORT: &str = "settings";
    /// The one app that may ask the log worker (ADR-0046).
    const LOGS: &str = "settings";
    /// The one app that may see which programs run (ADR-0027 item 6).
    const USAGE: &str = "usage";
    /// The one app that may read the logs (ADR-0046 section 6).
    const LOG_READ: &str = "event-viewer";
    /// The one app that may have programs installed and removed (ADR-0065).
    const PACKAGES: &str = "library";
    /// The one app that may have the whole home folder (ADR-0045).
    const HOME: &str = "files";
    /// The freedesktop.org main categories (Desktop Menu Specification),
    /// in menu order: the sub-groups of Programs, each shown only when it
    /// has an app. The heading is `menu-heading-<lowercase>`.
    const CATEGORIES: [&str; 11] = [
        "AudioVideo",
        "Development",
        "Education",
        "Game",
        "Graphics",
        "Network",
        "Office",
        "Science",
        "Settings",
        "Utility",
        "System",
    ];
    /// Apps the menu already has a row for (dimmed until installed).
    const PLACEHOLDERS: [(&str, &str); 1] = [("settings", "")];
    /// Built into the kernel's launcher, with its own fixed grants.
    const TERMINAL: &str = "terminal";

    pub struct App {
        pub id: String,
        icon: String,
        /// A main category, or none: then the app is listed under Programs
        /// itself, before the first heading.
        category: Option<String>,
        grants: u32,
        /// The file types it opens from Files (ADR-0045 section 7).
        opens: Vec<String>,
        /// The menu label in each language of `texts::LANGUAGES`.
        pub labels: Vec<String>,
    }

    impl App {
        pub fn label_id(&self) -> String {
            format!("menu-app-{}", self.id)
        }
    }

    pub fn read() -> Vec<App> {
        let root = Path::new("../../apps");
        println!("cargo:rerun-if-changed={}", root.display());
        let mut dirs: Vec<_> = fs::read_dir(root)
            .expect("apps/ is missing")
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.join("app.conf").is_file())
            .collect();
        dirs.sort();
        dirs.iter().map(|dir| read_one(dir)).collect()
    }

    fn read_one(dir: &Path) -> App {
        let path = dir.join("app.conf");
        println!("cargo:rerun-if-changed={}", path.display());
        let name = path.display().to_string();
        let source = fs::read_to_string(&path).unwrap();
        let mut keys = BTreeMap::new();
        for line in source
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (key, value) = line
                .split_once('=')
                .unwrap_or_else(|| panic!("{name}: expected `key = value`, got {line:?}"));
            let key = key.trim();
            assert!(
                keys.insert(key, value.trim()).is_none(),
                "{name}: {key} given twice"
            );
        }
        let icon = keys.remove("icon").unwrap_or("app-window");
        assert!(
            matches!(
                icon,
                "calculator"
                    | "grid-3x3"
                    | "club"
                    | "orbit"
                    | "folder"
                    | "app-window"
                    | "cloud-sun"
                    | "activity"
                    | "scroll-text"
                    | "package"
            ),
            "{name}: unknown icon {icon}"
        );
        let category = keys.remove("category").map(str::to_string);
        let opens: Vec<_> = keys
            .remove("opens")
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_string)
            .collect();
        assert!(
            opens.iter().all(|t| (1..=16).contains(&t.len())
                && t.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
            "{name}: `opens` takes extensions of 1-16 of a-z and 0-9, without the dot"
        );
        let mut take = |key: &str| {
            keys.remove(key)
                .unwrap_or_else(|| panic!("{name}: {key} is missing"))
                .to_string()
        };
        let (id, label, grants) = (take("id"), take("label"), take("grants"));
        assert!(
            keys.is_empty(),
            "{name}: unknown keys {:?}",
            keys.keys().collect::<Vec<_>>()
        );
        // The ID is the boot module, the binary and the folder.
        assert!(
            (1..=24).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && dir.file_name().is_some_and(|f| *f == *id),
            "{name}: id must be the folder name, 1-24 of a-z, 0-9 and -"
        );
        assert!(id != TERMINAL, "{name}: `terminal` is built in");
        if let Some(category) = &category {
            assert!(
                CATEGORIES.contains(&category.as_str()),
                "{name}: unknown category {category:?}; use one of {CATEGORIES:?} or leave it out"
            );
        }
        let mut bits = 0;
        let mut window = false;
        for grant in grants.split_whitespace() {
            let (_, bit) = GRANTS.iter().find(|(g, _)| *g == grant).unwrap_or_else(|| {
                panic!(
                    "{name}: unknown grant {grant:?}; known: {:?}",
                    GRANTS.map(|(g, _)| g)
                )
            });
            window |= grant == "window";
            bits |= bit;
        }
        assert!(window, "{name}: grants must include `window`");
        assert!(
            bits & 1 << 3 == 0 || bits & 1 << 2 != 0,
            "{name}: `files-rw` needs `files`"
        );
        assert!(
            opens.is_empty() || bits & 1 << 2 != 0,
            "{name}: `opens` needs `files`"
        );
        assert!(
            bits & 1 << 4 == 0 || id == THEME_IMPORT,
            "{name}: `theme-import` is for `{THEME_IMPORT}` only"
        );
        assert!(
            bits & 1 << 5 == 0 || id == LOGS,
            "{name}: `logs` is for `{LOGS}` only"
        );
        assert!(
            bits & 1 << 7 == 0 || id == USAGE,
            "{name}: `usage` is for `{USAGE}` only"
        );
        // What it reads stays in its window.
        assert!(
            bits & 1 << 8 == 0 || (id == LOG_READ && bits & 1 << 6 == 0),
            "{name}: `log-read` is for `{LOG_READ}` only, and never with `network`"
        );
        assert!(
            bits & 1 << 9 == 0 || (id == PACKAGES && bits & 1 << 6 == 0),
            "{name}: `packages` is for `{PACKAGES}` only, and never with `network`"
        );
        assert!(
            bits & 1 << 31 == 0 || (id == HOME && bits & 1 << 2 == 0),
            "{name}: `home` is for `{HOME}` only, and instead of `files`"
        );
        let labels = super::texts::LANGUAGES
            .iter()
            .map(|language| {
                let ftl = dir.join(format!("i18n/{language}.ftl"));
                println!("cargo:rerun-if-changed={}", ftl.display());
                fs::read_to_string(&ftl).ok().and_then(|text| {
                    let bundle = Bundle::parse(language, &text)
                        .unwrap_or_else(|error| panic!("{}: {error:?}", ftl.display()));
                    let mut out = String::new();
                    bundle
                        .has(&label)
                        .then(|| bundle.format(&label, &[], &mut out))
                        .map(|_| out)
                })
            })
            .collect::<Vec<_>>();
        let english = labels[0]
            .clone()
            .unwrap_or_else(|| panic!("{name}: no message {label:?} in i18n/en.ftl"));
        let labels = labels
            .into_iter()
            .map(|l| l.unwrap_or_else(|| english.clone()))
            .collect();
        App {
            id,
            category,
            icon: icon.to_owned(),
            grants: bits,
            opens,
            labels,
        }
    }

    pub fn generate(apps: &[App]) {
        for (index, app) in apps.iter().enumerate() {
            for kind in &app.opens {
                let other = apps[..index].iter().find(|a| a.opens.contains(kind));
                assert!(
                    other.is_none(),
                    "{} and {} both open {kind:?}; choosing between apps is not built yet",
                    other.map_or("", |a| &a.id),
                    app.id
                );
            }
        }
        let mut out = String::from(
            "/// Every app the launcher can start, terminal first.\npub const APPS: &[App] = &[\n",
        );
        writeln!(
            out,
            "    App {{ id: {TERMINAL:?}, label: \"menu-app-terminal\", grants: 0, opens: &[] }},"
        )
        .unwrap();
        for app in apps {
            writeln!(
                out,
                "    App {{ id: {:?}, label: {:?}, grants: {}, opens: &{:?} }},",
                app.id,
                app.label_id(),
                app.grants,
                app.opens
            )
            .unwrap();
        }
        out.push_str("];\n#[cfg(target_os = \"none\")]\npub fn dock_mask(index: Option<usize>) -> &'static [u8; 12900] { match index {\n");
        for (index, icon) in std::iter::once(TERMINAL)
            .chain(apps.iter().map(|app| app.icon.as_str()))
            .enumerate()
        {
            writeln!(
                out,
                r#"Some({index}) => include_bytes!(concat!(env!("OUT_DIR"), "/{icon}.alpha")),"#
            )
            .unwrap();
        }
        out.push_str(
            r#"_ => include_bytes!(concat!(env!("OUT_DIR"), "/app-window.alpha")),
        }}
        "#,
        );
        out.push_str(
            "\n/// The Programs group of the Apps menu.\npub const PROGRAM_ROWS: &[Row] = &[\n",
        );
        let row = |a: &App| format!("app({:?}, {:?})", a.label_id(), a.id);
        // Apps without a category come first, under Programs itself.
        for app in apps.iter().filter(|a| a.category.is_none()) {
            writeln!(out, "    {},", row(app)).unwrap();
        }
        for category in CATEGORIES {
            let placeholders = PLACEHOLDERS
                .iter()
                .filter(|(id, c)| *c == category && !apps.iter().any(|a| a.id == *id))
                .map(|(id, _)| format!("app(\"menu-app-{id}\", {id:?})"));
            let in_category = apps
                .iter()
                .filter(|a| a.category.as_deref() == Some(category));
            let mut rows: Vec<String> = placeholders.chain(in_category.map(row)).collect();
            // The terminal is built in and always closes the System group.
            if category == "System" {
                rows.push(format!("app(\"menu-app-{TERMINAL}\", {TERMINAL:?})"));
            }
            if !rows.is_empty() {
                let heading = category.to_lowercase();
                writeln!(out, "    Row::Heading(\"menu-heading-{heading}\"),").unwrap();
                for row in rows {
                    writeln!(out, "    {row},").unwrap();
                }
            }
        }
        out.push_str("];\n");
        // Settings > App permissions: one Permissions page per installed
        // app (ADR-0037 section 5); the terminal is part of the system.
        out.push_str(
            "/// The App permissions rows of the Settings group.\npub const PERMISSION_ROWS: &[Row] = &[\n",
        );
        let mut sorted: Vec<&App> = apps.iter().collect();
        sorted.sort_by(|a, b| a.labels[0].to_lowercase().cmp(&b.labels[0].to_lowercase()));
        for app in sorted {
            writeln!(
                out,
                "    Row::Entry {{ label: {:?}, hint: None, target: Target::Permissions({:?}) }},",
                app.label_id(),
                app.id
            )
            .unwrap();
        }
        out.push_str("];\n");
        let target = Path::new(&env::var_os("OUT_DIR").unwrap()).join("apps.rs");
        fs::write(target, out).unwrap();
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0

fn main() {
    texts::build();
    #[cfg(feature = "bundled-wallpaper")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        bundle::build();
    }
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
/// plain messages are allowed here: the desktop passes no arguments yet.
mod texts {
    use std::{env, fmt::Write, fs, path::Path};
    use toren_i18n::Bundle;

    /// Index order of `i18n::Language`.
    const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];

    pub fn build() {
        let bundles: Vec<Bundle> = LANGUAGES
            .iter()
            .map(|language| {
                let path = format!("i18n/{language}.ftl");
                println!("cargo:rerun-if-changed={path}");
                let source = fs::read_to_string(&path).unwrap();
                Bundle::parse(language, &source).unwrap_or_else(|error| panic!("{path}: {error:?}"))
            })
            .collect();
        let ids: Vec<&str> = bundles[0].ids().collect();
        let mut out = String::from("/// Message IDs, sorted.\npub const IDS: &[&str] = &[\n");
        for id in &ids {
            writeln!(out, "    {id:?},").unwrap();
        }
        writeln!(
            out,
            "];\n/// `TEXTS[language][index in IDS]`.\npub const TEXTS: [&[&str]; {}] = [",
            LANGUAGES.len()
        )
        .unwrap();
        for bundle in &bundles {
            out.push_str("    &[\n");
            for id in &ids {
                // A missing translation falls back to English;
                // tools/check-i18n.py rejects it in CI anyway.
                let source = if bundle.has(id) { bundle } else { &bundles[0] };
                let mut text = String::new();
                source.format(id, &[], &mut text);
                assert!(!text.contains("{$"), "{id}: the desktop takes no arguments");
                writeln!(out, "        {text:?},").unwrap();
            }
            out.push_str("    ],\n");
        }
        out.push_str("];\n");
        let target = Path::new(&env::var_os("OUT_DIR").unwrap()).join("texts.rs");
        fs::write(target, out).unwrap();
    }
}

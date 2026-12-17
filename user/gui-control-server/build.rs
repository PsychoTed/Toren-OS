// SPDX-License-Identifier: MIT OR Apache-2.0

fn main() {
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

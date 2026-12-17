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
    use zune_png::{
        PngDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace},
    };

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
        let out = env::var_os("OUT_DIR").unwrap();
        let out = Path::new(&out);
        let base = pixels(
            &assets.join("wallpaper"),
            wallpaper,
            &out.join("wallpaper.rgba"),
            None,
        );
        let overlay = overlay.map_or_else(
            || "None".to_owned(),
            |name| {
                let image = pixels(
                    &assets.join("logo"),
                    name,
                    &out.join("overlay.rgba"),
                    Some(768),
                );
                format!(
                    "Some(Overlay {{ image: {image}, anchor: Anchor::{anchor}, scale: {scale} }})"
                )
            },
        );
        fs::write(
            out.join("wallpaper.rs"),
            format!("Theme {{ base: {base}, overlay: {overlay} }}"),
        )
        .unwrap();
    }

    fn pixels(dir: &Path, name: &str, out: &Path, max_edge: Option<usize>) -> String {
        assert!(
            name.ends_with(".png")
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        );
        let path = dir.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(path).unwrap();
        let mut decoder = PngDecoder::new(ZCursor::new(bytes.as_slice()));
        decoder.decode_headers().expect("invalid bundled PNG");
        let (width, height) = decoder.dimensions().unwrap();
        assert!(width > 0 && height > 0 && width <= 16384 && height <= 16384);
        assert!(width * height <= (64 << 20) / 4);
        let colorspace = decoder.colorspace().unwrap();
        let decoded = decoder.decode_raw().expect("could not decode bundled PNG");
        let rgba = match colorspace {
            ColorSpace::RGBA if decoded.len() == width * height * 4 => decoded,
            ColorSpace::RGB if decoded.len() == width * height * 3 => decoded
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect(),
            _ => panic!("expected 8-bit RGB or RGBA PNG"),
        };
        let (width, height, rgba) = match max_edge.filter(|&edge| width.max(height) > edge) {
            Some(edge) => {
                let longest = width.max(height);
                let scaled_width = (width * edge / longest).max(1);
                let scaled_height = (height * edge / longest).max(1);
                let mut scaled = Vec::with_capacity(scaled_width * scaled_height * 4);
                for y in 0..scaled_height {
                    let row = y * height / scaled_height;
                    for x in 0..scaled_width {
                        let column = x * width / scaled_width;
                        let offset = (row * width + column) * 4;
                        scaled.extend_from_slice(&rgba[offset..offset + 4]);
                    }
                }
                (scaled_width, scaled_height, scaled)
            }
            None => (width, height, rgba),
        };
        fs::write(out, rgba).unwrap();
        let file = out.file_name().unwrap().to_str().unwrap();
        format!(
            "Image {{ width: {width}, height: {height}, rgba: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\")) }}"
        )
    }
}

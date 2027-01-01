// SPDX-License-Identifier: MIT OR Apache-2.0
//! The logo and the letters of the boot picture as plain pixels, so that the program that asks for the disk's password
//! reads neither a PNG nor a font.

use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};
use std::{collections::BTreeSet, env, fmt::Write, fs, path::Path};

const FONT: &str = "../../assets/fonts/NotoSans-Regular.ttf";
const LOGO: &str = "../../assets/logo/boot-logo.png";
const TEXTS: &str = "src/texts.rs";
/// The ordinary and the small text, for a screen at 100, 150 and 200 %.
const SIZES: [[u32; 2]; 3] = [[18, 14], [27, 21], [36, 28]];
/// Points in each pixel, across and down.
const FINE: usize = 8;

type Point = (f64, f64);

#[derive(Default)]
struct Lines {
    contours: Vec<Vec<Point>>,
    at: Point,
}

impl OutlinePen for Lines {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = (x.into(), y.into());
        self.contours.push(vec![self.at]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = (x.into(), y.into());
        self.contours.last_mut().unwrap().push(self.at);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c): (Point, Point, Point) =
            (self.at, (x1.into(), y1.into()), (x.into(), y.into()));
        for i in 1..=8 {
            let t = f64::from(i) / 8.0;
            let mix = |a: f64, b: f64, c: f64| {
                (1.0 - t) * (1.0 - t) * a + 2.0 * t * (1.0 - t) * b + t * t * c
            };
            self.line_to(mix(a.0, b.0, c.0) as f32, mix(a.1, b.1, c.1) as f32);
        }
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        panic!("{FONT} has TrueType curves only");
    }
    fn close(&mut self) {}
}

/// How much of each pixel the contours cover, in a box of `w` by `h` pixels from (`left`, `top`), with y downwards.
fn cover(contours: &[Vec<Point>], left: i32, top: i32, w: usize, h: usize) -> Vec<u8> {
    let mut hits = vec![0u32; w * h];
    for row in 0..h * FINE {
        let y = f64::from(top) + (row as f64 + 0.5) / FINE as f64;
        // Where the line at `y` crosses an edge, and the edge's direction.
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        for contour in contours {
            for (i, &a) in contour.iter().enumerate() {
                let b = contour[(i + 1) % contour.len()];
                if (a.1 <= y) != (b.1 <= y) {
                    let x = a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1);
                    crossings.push((x, if a.1 < b.1 { 1 } else { -1 }));
                }
            }
        }
        for column in 0..w * FINE {
            let x = f64::from(left) + (column as f64 + 0.5) / FINE as f64;
            let turns: i32 = crossings.iter().filter(|c| c.0 <= x).map(|c| c.1).sum();
            hits[row / FINE * w + column / FINE] += u32::from(turns != 0);
        }
    }
    let all = (FINE * FINE) as u32;
    hits.iter().map(|n| (n * 255 / all) as u8).collect()
}

fn letters(out: &mut String, pixels: &mut Vec<u8>) {
    let file = fs::read(FONT).unwrap();
    let font = FontRef::new(&file).unwrap();
    let place = LocationRef::default();
    let (map, outlines) = (font.charmap(), font.outline_glyphs());
    let mut letters: BTreeSet<char> = (' '..='~').collect();
    letters.extend(
        fs::read_to_string(TEXTS)
            .unwrap()
            .chars()
            .filter(|c| !c.is_control()),
    );
    for size in SIZES.into_iter().flatten() {
        let px = Size::new(size as f32);
        let (metrics, widths) = (font.metrics(px, place), font.glyph_metrics(px, place));
        let (up, down) = (metrics.ascent.ceil(), (-metrics.descent).ceil());
        write!(
            out,
            "Font {{ ascent: {up}, height: {}, letters: &[",
            up + down
        )
        .unwrap();
        for &letter in &letters {
            let glyph = map
                .map(letter)
                .unwrap_or_else(|| panic!("{FONT} has no {letter:?}"));
            let mut pen = Lines::default();
            outlines
                .get(glyph)
                .unwrap()
                .draw(DrawSettings::unhinted(px, place), &mut pen)
                .unwrap();
            for point in pen.contours.iter_mut().flatten() {
                point.1 = -point.1;
            }
            let points = || pen.contours.iter().flatten();
            let edge = |of: fn(&Point) -> f64, pick: fn(f64, f64) -> f64| {
                points().map(of).reduce(pick).unwrap_or(0.0)
            };
            let (left, top) = (
                edge(|p| p.0, f64::min).floor() as i32,
                edge(|p| p.1, f64::min).floor() as i32,
            );
            let (right, bottom) = (
                edge(|p| p.0, f64::max).ceil() as i32,
                edge(|p| p.1, f64::max).ceil() as i32,
            );
            let (w, h) = ((right - left) as usize, (bottom - top) as usize);
            let advance = (widths.advance_width(glyph).unwrap() * 64.0).round() as i32;
            write!(
                out,
                "Letter {{ letter: {letter:?}, advance: {advance}, left: {left}, top: {top}, w: {w}, h: {h}, at: {} }}, ",
                pixels.len()
            )
            .unwrap();
            pixels.extend(cover(&pen.contours, left, top, w, h));
        }
        out.push_str("] },\n");
    }
}

fn main() {
    for file in [FONT, LOGO, TEXTS, "build.rs"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let out = env::var_os("OUT_DIR").unwrap();
    let out = Path::new(&out);

    let png = fs::read(LOGO).unwrap();
    let mut decoder =
        zune_png::PngDecoder::new(zune_png::zune_core::bytestream::ZCursor::new(&png));
    let logo = decoder.decode_raw().unwrap();
    let (w, h) = decoder.dimensions().unwrap();
    assert!(
        w == h && logo.len() == w * h * 4,
        "{LOGO}: a square RGBA picture of 8 bits"
    );
    fs::write(out.join("logo.rgba"), logo).unwrap();

    let (mut code, mut pixels) = (String::new(), Vec::new());
    write!(
        code,
        "pub const LOGO_SIZE: usize = {w};\npub static FONTS: [Font; {}] = [\n",
        SIZES.len() * 2
    )
    .unwrap();
    letters(&mut code, &mut pixels);
    code.push_str("];\n");
    fs::write(out.join("letters.alpha"), pixels).unwrap();
    fs::write(out.join("letters.rs"), code).unwrap();
}

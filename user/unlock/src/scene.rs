// SPDX-License-Identifier: MIT OR Apache-2.0
//! The picture while Toren starts, and the login box in it. It is drawn into a block of pixels (`0xRRGGBB`) that lies in the
//! middle of the screen; the rest of the screen has the background's colour. No system calls: the host tests draw it too.
//!
//! What it looks like is decided by the constants here and by `assets/logo/boot-logo.png`.

use crate::texts::{STEPS, Texts};

/// The console's and the desktop's own background, so that nothing flashes between them.
pub const BACKGROUND: u32 = 0x10141C;
const TEXT: u32 = 0xC8CCD4;
const DIM: u32 = 0x8A93A3;
const GOLD: u32 = 0xD99A45;
const LIGHT: u32 = 0xF4D39A;
const TRACK: u32 = 0x26303F;
const FIELD: u32 = 0x1C2430;
const ERROR: u32 = 0xFF6B6B;

/// The block's size at 100 %. The smallest screen is not smaller.
const WIDTH: usize = 640;
const HEIGHT: usize = 480;
const LOGO: usize = 200;
const LOGO_Y: usize = 6;
const BAR: (usize, usize) = (280, 6);
const BAR_Y: usize = 250;

/// The bar's full length in [`View::bar`].
pub const FULL: u32 = 1000;

pub struct Letter {
    letter: char,
    /// To the next letter, in 64ths of a pixel.
    advance: i32,
    left: i32,
    /// From the line that the letters stand on, downwards.
    top: i32,
    w: usize,
    h: usize,
    at: usize,
}

pub struct Font {
    ascent: i32,
    height: i32,
    letters: &'static [Letter],
}

include!(concat!(env!("OUT_DIR"), "/letters.rs"));
static LETTERS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/letters.alpha"));
static LOGO_PIXELS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/logo.rgba"));

impl Font {
    fn letter(&self, letter: char) -> Option<&'static Letter> {
        let find = |c: char| self.letters.binary_search_by_key(&c, |l| l.letter).ok();
        self.letters.get(find(letter).or_else(|| find('?'))?)
    }

    fn width(&self, text: &str) -> i32 {
        let advance = |c| self.letter(c).map_or(0, |l| l.advance);
        (text.chars().map(advance).sum::<i32>() + 63) / 64
    }
}

/// What is typed, as it may be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    /// A dot for each character of a password.
    Dots(usize),
    /// The recovery words are shown, as on the text console.
    Words(&'a str),
}

/// A line under the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note<'a> {
    None,
    Checking,
    Error(&'a str),
}

pub struct Login<'a> {
    pub shown: Shown<'a>,
    pub note: Note<'a>,
}

pub struct View<'a> {
    pub texts: &'static Texts,
    /// How far the start has come, of [`FULL`].
    pub bar: u32,
    /// Moves the light in the bar, which tells that the computer is not hanging: 0 to [`FULL`].
    pub light: u32,
    pub step: usize,
    /// The keyboard layout's short name: a password that is right and refused is often another layout.
    pub keymap: &'a str,
    pub login: Option<Login<'a>>,
}

/// 100, 150 or 200 % as 2, 3 or 4 halves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale(usize);

impl Scale {
    pub fn of(width: usize, height: usize) -> Self {
        Self(match height.min(width * 9 / 16) {
            1800.. => 4,
            1300.. => 3,
            _ => 2,
        })
    }

    fn px(self, n: usize) -> usize {
        n * self.0 / 2
    }

    /// The block's width and height on a screen of this size.
    pub fn block(self, width: usize, height: usize) -> (usize, usize) {
        (self.px(WIDTH).min(width), self.px(HEIGHT).min(height))
    }

    /// The block's rows that the bar is in: all that changes while a step takes its time.
    pub fn bar_rows(self) -> core::ops::Range<usize> {
        self.px(BAR_Y)..self.px(BAR_Y + BAR.1)
    }

    fn fonts(self) -> (&'static Font, &'static Font) {
        let at = (self.0 - 2) * 2;
        (&FONTS[at], &FONTS[at + 1])
    }
}

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub scale: Scale,
}

fn mix(under: u32, over: u32, cover: u32) -> u32 {
    let part = |shift: u32| {
        let (a, b) = (under >> shift & 0xFF, over >> shift & 0xFF);
        ((a * (255 - cover) + b * cover + 127) / 255) << shift
    };
    part(16) | part(8) | part(0)
}

impl Canvas<'_> {
    fn blend(&mut self, x: i32, y: i32, color: u32, cover: u32) {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if x < self.width
            && let Some(pixel) = self.pixels.get_mut(y * self.width + x)
        {
            *pixel = mix(*pixel, color, cover);
        }
    }

    /// A box with round corners. `color` is asked for each column, from the box's left edge.
    fn round(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        r: usize,
        color: impl Fn(usize) -> u32,
    ) {
        // Four points in each direction of a pixel in a corner.
        let r8 = (r * 8) as i64;
        for row in 0..h {
            for column in 0..w {
                let near = |at: usize, size: usize| at < r || at >= size - r;
                let mut cover = 255;
                if near(column, w) && near(row, h) {
                    let from = |at: usize, size: usize| {
                        if at < r { r8 } else { (size - r) as i64 * 8 }
                    };
                    let (mx, my) = (from(column, w), from(row, h));
                    let inside = (0..16)
                        .filter(|i| {
                            let dx = column as i64 * 8 + i % 4 * 2 + 1 - mx;
                            let dy = row as i64 * 8 + i / 4 * 2 + 1 - my;
                            dx * dx + dy * dy <= r8 * r8
                        })
                        .count() as u32;
                    cover = inside * 255 / 16;
                }
                self.blend((x + column) as i32, (y + row) as i32, color(column), cover);
            }
        }
    }

    /// One line of text with its top at `y`; where the next letter would be.
    fn text(&mut self, font: &Font, x: i32, y: i32, text: &str, color: u32) -> i32 {
        let mut pen = x * 64;
        for c in text.chars() {
            let Some(letter) = font.letter(c) else {
                continue;
            };
            let (left, top) = ((pen + 32) / 64 + letter.left, y + font.ascent + letter.top);
            for row in 0..letter.h {
                for column in 0..letter.w {
                    let cover = LETTERS[letter.at + row * letter.w + column];
                    self.blend(left + column as i32, top + row as i32, color, cover.into());
                }
            }
            pen += letter.advance;
        }
        (pen + 32) / 64
    }

    fn centred(&mut self, font: &Font, y: usize, text: &str, color: u32) {
        let x = (self.width as i32 - font.width(text)) / 2;
        self.text(font, x, y as i32, text, color);
    }

    fn logo(&mut self) {
        let size = self.scale.px(LOGO);
        let (x0, y0) = (
            (self.width - size.min(self.width)) / 2,
            self.scale.px(LOGO_Y),
        );
        // The pixels of the picture that a pixel here covers.
        let part = |at: usize| at * LOGO_SIZE / size..((at + 1) * LOGO_SIZE).div_ceil(size);
        for y in 0..size {
            for x in 0..size {
                let (mut sum, mut cover, mut count) = ([0u32; 3], 0, 0);
                for sy in part(y) {
                    for sx in part(x) {
                        let at = (sy * LOGO_SIZE + sx) * 4;
                        let pixel = &LOGO_PIXELS[at..at + 4];
                        let alpha = u32::from(pixel[3]);
                        for (sum, &c) in sum.iter_mut().zip(pixel) {
                            *sum += u32::from(c) * alpha;
                        }
                        cover += alpha;
                        count += 1;
                    }
                }
                if cover != 0 {
                    let [r, g, b] = sum.map(|c| c / cover);
                    let color = r << 16 | g << 8 | b;
                    self.blend((x0 + x) as i32, (y0 + y) as i32, color, cover / count);
                }
            }
        }
    }

    /// The bar alone, over whatever it showed.
    pub fn bar(&mut self, bar: u32, light: u32) {
        let s = self.scale;
        let (w, h) = (s.px(BAR.0), s.px(BAR.1));
        let (x, y) = ((self.width - w.min(self.width)) / 2, s.px(BAR_Y));
        for row in s.bar_rows() {
            self.pixels[row * self.width..][x..x + w].fill(BACKGROUND);
        }
        self.round(x, y, w, h, h / 2, |_| TRACK);
        let done = (w * bar.min(FULL) as usize / FULL as usize).max(h);
        // The light runs from before the bar's start to after its end.
        let wide = s.px(40);
        let middle = light as usize * (done + 2 * wide) / FULL as usize;
        self.round(x, y, done, h, h / 2, |column| {
            let far = (column + wide).abs_diff(middle).min(wide);
            mix(GOLD, LIGHT, ((wide - far) * 255 / wide) as u32)
        });
    }

    pub fn draw(&mut self, view: &View) {
        self.pixels.fill(BACKGROUND);
        self.logo();
        let (font, small) = self.scale.fonts();
        let s = self.scale;
        match &view.login {
            None => {
                self.bar(view.bar, view.light);
                let step = view.texts.steps[view.step.min(STEPS - 1)];
                self.centred(font, s.px(BAR_Y + 22), step, TEXT);
            }
            Some(login) => self.login(view, login),
        }
        self.centred(small, s.px(HEIGHT - 26), view.texts.show_text, DIM);
    }

    fn login(&mut self, view: &View, login: &Login) {
        let (font, small) = self.scale.fonts();
        let s = self.scale;
        let t = view.texts;
        let (title, width, height, keys) = match login.shown {
            Shown::Dots(_) => (t.password, 360, 40, t.to_words),
            Shown::Words(_) => (t.words, 600, 108, t.to_password),
        };
        self.centred(font, s.px(222), title, TEXT);
        let (w, h) = (s.px(width), s.px(height));
        let (x, y) = ((self.width - w.min(self.width)) / 2, s.px(254));
        let line = s.px(2);
        self.round(x, y, w, h, s.px(8), |_| GOLD);
        self.round(
            x + line,
            y + line,
            w - 2 * line,
            h - 2 * line,
            s.px(8) - line,
            |_| FIELD,
        );
        let pad = s.px(14);
        let (left, room) = ((x + pad) as i32, w - 2 * pad);
        let typed = if width == 600 { small } else { font };
        let high = typed.height as usize;
        let (caret_x, caret_y) = match login.shown {
            Shown::Dots(n) => {
                let (dot, step) = (s.px(8), s.px(14));
                let n = n.min(room / step);
                for i in 0..n {
                    self.round(
                        x + pad + i * step,
                        y + (h - dot) / 2,
                        dot,
                        dot,
                        dot / 2,
                        |_| TEXT,
                    );
                }
                (left + (n * step) as i32, y + (h - high) / 2)
            }
            Shown::Words(words) => self.words(typed, words, (left, y + s.px(8)), room),
        };
        if login.note != Note::Checking {
            for row in 0..high {
                for column in 0..line {
                    self.blend(caret_x + column as i32, (caret_y + row) as i32, GOLD, 255);
                }
            }
        }
        let under = y + h;
        match login.note {
            Note::None => {}
            Note::Checking => self.centred(small, under + s.px(8), t.checking, TEXT),
            Note::Error(text) => self.centred(small, under + s.px(8), text, ERROR),
        }
        self.centred(small, under + s.px(34), keys, DIM);
        self.centred(small, under + s.px(54), t.skip, DIM);
        // "Keyboard layout: se"
        let parts = [t.keyboard, ": ", view.keymap];
        let wide: i32 = parts.iter().map(|p| small.width(p)).sum();
        let mut x = (self.width as i32 - wide) / 2;
        // Under the longer field there is no row left of its own.
        if matches!(login.shown, Shown::Dots(_)) {
            for part in parts {
                x = self.text(small, x, (under + s.px(80)) as i32, part, DIM);
            }
        }
    }

    /// The words on lines of their own length; where the next letter comes.
    fn words(
        &mut self,
        font: &Font,
        words: &str,
        (x, y): (i32, usize),
        room: usize,
    ) -> (i32, usize) {
        let (mut at, mut row) = (x, y);
        for word in words.split_inclusive(' ') {
            if at + font.width(word.trim_end()) > x + room as i32 && at != x {
                (at, row) = (x, row + font.height as usize);
            }
            at = self.text(font, at, row as i32, word, TEXT);
        }
        (at, row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::{ALL, Texts as T};

    fn draw(width: usize, height: usize, view: &View) -> (Vec<u32>, usize, usize) {
        let scale = Scale::of(width, height);
        let (w, h) = scale.block(width, height);
        let mut pixels = vec![0; w * h];
        Canvas {
            pixels: &mut pixels,
            width: w,
            scale,
        }
        .draw(view);
        // `BOOT_PICTURES=<folder> cargo test -p unlock` keeps what was drawn.
        if let Some(folder) = std::env::var_os("BOOT_PICTURES") {
            let kind = match &view.login {
                None => "loading",
                Some(Login {
                    shown: Shown::Dots(_),
                    ..
                }) => "password",
                Some(_) => "words",
            };
            let name = format!(
                "{width}x{height}-{kind}-{}.ppm",
                view.texts.steps[2][..4].replace(' ', "_")
            );
            let mut file = format!("P6 {w} {h} 255\n").into_bytes();
            file.extend(
                pixels
                    .iter()
                    .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
            );
            std::fs::write(std::path::Path::new(&folder).join(name), file).unwrap();
        }
        (pixels, w, h)
    }

    const SCREENS: [(usize, usize); 5] = [
        (640, 480),
        (800, 600),
        (1920, 1080),
        (2560, 1440),
        (3840, 2160),
    ];

    #[test]
    fn every_language_fits_on_every_screen() {
        let words = "abandon ".repeat(24);
        for texts in ALL {
            for (width, height) in SCREENS {
                let (w, _) = Scale::of(width, height).block(width, height);
                let (font, small) = Scale::of(width, height).fonts();
                let room = w as i32 - 16;
                for text in texts.steps.iter().chain([&texts.password, &texts.words]) {
                    assert!(font.width(text) <= room, "{text}");
                }
                let T {
                    to_words,
                    to_password,
                    skip,
                    show_text,
                    ..
                } = texts;
                for text in [
                    to_words,
                    to_password,
                    skip,
                    show_text,
                    texts.wrong,
                    texts.not_a_key,
                    texts.count,
                    texts.unknown,
                    texts.little_memory,
                    texts.failed,
                ] {
                    assert!(
                        small.width(text) <= room,
                        "{text}: {} of {room}",
                        small.width(text)
                    );
                }
                let view = |login| View {
                    texts,
                    bar: 400,
                    light: 500,
                    step: 2,
                    keymap: "se",
                    login,
                };
                draw(width, height, &view(None));
                draw(
                    width,
                    height,
                    &view(Some(Login {
                        shown: Shown::Dots(9),
                        note: Note::Error(texts.wrong),
                    })),
                );
                // Nothing of the words comes outside their field.
                let (pixels, w, _) = draw(
                    width,
                    height,
                    &view(Some(Login {
                        shown: Shown::Words(&words),
                        note: Note::None,
                    })),
                );
                let s = Scale::of(width, height);
                for y in s.px(254)..s.px(254 + 108) {
                    assert!(
                        pixels[y * w..][..(w - s.px(600)) / 2]
                            .iter()
                            .all(|&p| p == BACKGROUND)
                    );
                }
            }
        }
    }

    #[test]
    fn the_bar_grows_with_the_steps() {
        let gold = |bar| {
            let scale = Scale::of(1920, 1080);
            let (w, h) = scale.block(1920, 1080);
            let mut pixels = vec![BACKGROUND; w * h];
            Canvas {
                pixels: &mut pixels,
                width: w,
                scale,
            }
            .bar(bar, 0);
            let row = (scale.bar_rows().start + scale.bar_rows().end) / 2;
            pixels[row * w..][..w]
                .iter()
                .filter(|&&p| p != BACKGROUND && p != TRACK)
                .count()
        };
        assert!(gold(0) < gold(300) && gold(300) < gold(FULL));
        assert_eq!(gold(FULL), 280);
    }

    #[test]
    fn a_long_password_stays_in_its_field_and_unknown_letters_are_shown() {
        let view = View {
            texts: ALL[0],
            bar: 0,
            light: 0,
            step: 0,
            keymap: "us",
            login: Some(Login {
                shown: Shown::Dots(1024),
                note: Note::None,
            }),
        };
        let (pixels, w, _) = draw(1024, 768, &view);
        assert!(
            pixels[274 * w..][..(w - 360) / 2]
                .iter()
                .all(|&p| p == BACKGROUND)
        );
        let font = Scale::of(1024, 768).fonts().0;
        assert_eq!(font.width("\u{4e00}"), font.width("?"));
    }
}

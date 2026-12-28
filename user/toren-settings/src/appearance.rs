// SPDX-License-Identifier: MIT OR Apache-2.0
//! Numeric desktop settings. Only the settings service and shell parse text.
use super::{Client, ClientError, Key, Language, NIGHT, Palette, Status, Theme, Value};
use core::{
    fmt,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
};
use libtoren::{Deadline, Error, Message};

const INHERIT: u32 = 1 << 24;
const MODES: [&str; 2] = ["off", "wallpaper"];
const STRENGTHS: [&str; 3] = ["light", "medium", "strong"];
/// `theme.terminal.colors`: where the terminal gets the colours it does not set itself.
const TERMINALS: [&str; 3] = ["auto", "theme", "console"];
const SURFACES: [&str; 5] = ["top_bar", "dock", "menu", "overview", "titlebars"];

impl Key {
    pub const fn is_style(self) -> bool {
        let key = self as u32;
        (key >= Self::OverrideBackground as u32 && key <= Self::GlassSurfaces as u32)
            || (key >= Self::TerminalColors as u32 && key <= Self::TerminalError as u32)
    }
    pub fn is_theme(self) -> bool {
        self == Self::Theme || self.is_style()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Setting(Key, u32);
impl Setting {
    pub(super) const fn default_for(k: Key) -> Self {
        use Key::*;
        Self(
            k,
            match k {
                CornerRadius => 12,
                WindowShadow | GlassMode | GlassStrength => 1,
                GlassOpacity => 70,
                GlassSurfaces => 15,
                TerminalColors => 0,
                _ => INHERIT,
            },
        )
    }
    pub(super) fn key(self) -> Key {
        self.0
    }
    pub(super) fn raw(self) -> u32 {
        self.1
    }
    pub(super) fn decode(k: Key, n: u32) -> Option<Self> {
        use Key::*;
        let valid = match k {
            CornerRadius => n <= 16,
            WindowShadow | GlassMode => n <= 1,
            GlassStrength | TerminalColors => n <= 2,
            GlassOpacity => (55..=90).contains(&n),
            GlassSurfaces => n < 32,
            _ => k.is_style() && n <= INHERIT,
        };
        valid.then_some(Self(k, n))
    }
    pub(super) fn parse(k: Key, s: &str) -> Option<Self> {
        use Key::*;
        let index = |items: &[&str]| items.iter().position(|v| *v == s).map(|i| i as u32);
        let n = match k {
            CornerRadius => s.parse::<i64>().ok()?.clamp(0, 16) as u32,
            GlassOpacity => s.parse::<i64>().ok()?.clamp(55, 90) as u32,
            WindowShadow => u32::from(s.parse::<bool>().ok()?),
            GlassMode => index(&MODES)?,
            GlassStrength => index(&STRENGTHS)?,
            TerminalColors => index(&TERMINALS)?,
            GlassSurfaces => {
                let mut bits = 0;
                let list = s.strip_prefix('[')?.strip_suffix(']')?.trim();
                if !list.is_empty() {
                    for item in list.split(',') {
                        let name = item.trim().strip_prefix('"')?.strip_suffix('"')?;
                        let bit = 1 << SURFACES.iter().position(|v| *v == name)?;
                        if bits & bit != 0 {
                            return None;
                        }
                        bits |= bit;
                    }
                }
                bits
            }
            _ if s == "inherit" => INHERIT,
            _ => {
                let hex = s.strip_prefix('#')?;
                if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                u32::from_str_radix(hex, 16).ok()?
            }
        };
        Self::decode(k, n)
    }
}
impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Key::*;
        let Self(k, n) = *self;
        match k {
            CornerRadius | GlassOpacity => write!(f, "{n}"),
            WindowShadow => write!(f, "{}", n != 0),
            GlassMode => f.write_str(MODES[n as usize]),
            GlassStrength => f.write_str(STRENGTHS[n as usize]),
            TerminalColors => f.write_str(TERMINALS[n as usize]),
            GlassSurfaces => {
                f.write_str("[")?;
                let mut sep = "";
                for (i, name) in SURFACES.iter().enumerate() {
                    if n & (1 << i) != 0 {
                        write!(f, "{sep}\"{name}\"")?;
                        sep = ",";
                    }
                }
                f.write_str("]")
            }
            _ if n == INHERIT => f.write_str("inherit"),
            _ => write!(f, "#{n:06X}"),
        }
    }
}

pub type Values = [Value; Key::ALL.len()];
pub const fn defaults() -> Values {
    let mut v = [Value::Theme(Theme::Night); Key::ALL.len()];
    let mut i = 0;
    while i < v.len() {
        v[i] = Key::ALL[i].default_value();
        i += 1;
    }
    v
}
pub fn reset_theme(values: &mut Values) {
    for k in Key::ALL {
        if k.is_theme() {
            values[k as usize] = k.default_value();
        }
    }
}

// IEC sRGB transfer curve, rounded to millionths. No floating point in the guest.
const LINEAR: [u32; 256] = [
    0, 304, 607, 911, 1214, 1518, 1821, 2125, 2428, 2732, 3035, 3347, 3677, 4025, 4391, 4777, 5182,
    5605, 6049, 6512, 6995, 7499, 8023, 8568, 9134, 9721, 10330, 10960, 11612, 12286, 12983, 13702,
    14444, 15209, 15996, 16807, 17642, 18500, 19382, 20289, 21219, 22174, 23153, 24158, 25187,
    26241, 27321, 28426, 29557, 30713, 31896, 33105, 34340, 35601, 36889, 38204, 39546, 40915,
    42311, 43735, 45186, 46665, 48172, 49707, 51269, 52861, 54480, 56128, 57805, 59511, 61246,
    63010, 64803, 66626, 68478, 70360, 72272, 74214, 76185, 78187, 80220, 82283, 84376, 86500,
    88656, 90842, 93059, 95307, 97587, 99899, 102242, 104616, 107023, 109462, 111932, 114435,
    116971, 119538, 122139, 124772, 127438, 130136, 132868, 135633, 138432, 141263, 144128, 147027,
    149960, 152926, 155926, 158961, 162029, 165132, 168269, 171441, 174647, 177888, 181164, 184475,
    187821, 191202, 194618, 198069, 201556, 205079, 208637, 212231, 215861, 219526, 223228, 226966,
    230740, 234551, 238398, 242281, 246201, 250158, 254152, 258183, 262251, 266356, 270498, 274677,
    278894, 283149, 287441, 291771, 296138, 300544, 304987, 309469, 313989, 318547, 323143, 327778,
    332452, 337164, 341914, 346704, 351533, 356400, 361307, 366253, 371238, 376262, 381326, 386429,
    391572, 396755, 401978, 407240, 412543, 417885, 423268, 428690, 434154, 439657, 445201, 450786,
    456411, 462077, 467784, 473531, 479320, 485150, 491021, 496933, 502886, 508881, 514918, 520996,
    527115, 533276, 539479, 545724, 552011, 558340, 564712, 571125, 577580, 584078, 590619, 597202,
    603827, 610496, 617207, 623960, 630757, 637597, 644480, 651406, 658375, 665387, 672443, 679542,
    686685, 693872, 701102, 708376, 715694, 723055, 730461, 737910, 745404, 752942, 760525, 768151,
    775822, 783538, 791298, 799103, 806952, 814847, 822786, 830770, 838799, 846873, 854993, 863157,
    871367, 879622, 887923, 896269, 904661, 913099, 921582, 930111, 938686, 947307, 955973, 964686,
    973445, 982251, 991102, 1000000,
];
fn luminance([r, g, b]: [u8; 3]) -> u64 {
    let lin = |v: u8| u64::from(LINEAR[v as usize]);
    2126 * lin(r) + 7152 * lin(g) + 722 * lin(b)
}
/// Compare without rounding the ratio. Threshold is in tenths (45 or 70).
pub fn meets_contrast(a: [u8; 3], b: [u8; 3], minimum: u8) -> bool {
    let x = luminance(a) + 500_000_000;
    let y = luminance(b) + 500_000_000;
    x.max(y) * 10 >= x.min(y) * u64::from(minimum)
}
/// Bound the complete luminance interval, including colours between the endpoints.
pub fn meets_contrast_range(ink: [u8; 3], dark: [u8; 3], light: [u8; 3], minimum: u8) -> bool {
    let y = luminance(ink);
    (y < luminance(dark) || y > luminance(light))
        && meets_contrast(ink, dark, minimum)
        && meets_contrast(ink, light, minimum)
}
// OKLab in millionths. The LMS matrix has nonnegative rows summing to
// one, so even the cube of the largest fixed-point root fits in i64.
const MIN_DELTA_E_OK: i64 = 100_000;
fn oklab(rgb: [u8; 3]) -> [i64; 3] {
    let [r, g, b] = rgb.map(|c| i64::from(LINEAR[c as usize]));
    let root = |x: i64, y: i64, z: i64| {
        let target = (x * r + y * g + z * b) * 1_000_000;
        let mut lo = 0i64;
        let mut hi = 1_000_001i64;
        while hi - lo > 1 {
            let mid = (hi + lo) / 2;
            if mid.pow(3) <= target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    };
    let l = root(412222, 536333, 51445);
    let m = root(211903, 680700, 107397);
    let s = root(88302, 281719, 629979);
    [
        (210454 * l + 793618 * m - 4072 * s) / 1_000_000,
        (1977998 * l - 2428592 * m + 450594 * s) / 1_000_000,
        (25904 * l + 782772 * m - 808676 * s) / 1_000_000,
    ]
}
fn reserved(colour: [u8; 3]) -> bool {
    let lab = oklab(colour);
    [super::SYSTEM_GOLD].into_iter().any(|marker| {
        lab.into_iter()
            .zip(oklab(marker))
            .map(|(a, b)| (a - b).pow(2))
            .sum::<i64>()
            < MIN_DELTA_E_OK.pow(2)
    })
}
/// In the order of the `theme.terminal.*` colour keys.
fn terminal_roles(p: &Palette) -> [[u8; 3]; 8] {
    [
        p.background,
        p.text,
        p.text_bright,
        p.text_dim,
        p.accent,
        p.ok,
        p.warning,
        p.error,
    ]
}
fn pack([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

// One IPC revision contains ten resolved colours, seven style fields, language
// and the terminal's eight resolved colours.
const TERMINAL: usize = 18;
const WORDS: usize = TERMINAL + 8;
pub const SNAPSHOT_BYTES: usize = 24 + WORDS * 4;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Appearance([u32; WORDS]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Style {
    pub corner_radius: u8,
    pub window_shadow: bool,
    pub wallpaper_glass: bool,
    pub tint: [u8; 3],
    pub opacity: u8,
    /// 0 light, 1 medium, 2 strong.
    pub strength: u8,
    /// Bits 0..4: top bar, dock, menu, overview, title bars.
    pub surfaces: u8,
}

impl Appearance {
    /// Resolve only complete typed settings. The distance rule (ADR-0070)
    /// applies to explicit RGBs; the bundled themes are checked by a test.
    pub fn resolve(v: &Values) -> Result<Self, Status> {
        Self::diagnose(v, &mut 0)
    }
    /// One bit per foreground/background pair, shared with theme check.
    pub fn diagnose(v: &Values, failed: &mut u32) -> Result<Self, Status> {
        *failed = 0;
        use Key::*;
        let Value::Theme(theme) = v[Theme as usize] else {
            return Err(Status::Malformed);
        };
        let base = theme.palette();
        let mut words = [0; WORDS];
        let raw = |key: Key| v[key as usize].raw();
        let roles = [
            base.background,
            base.surface,
            base.surface_raised,
            base.text,
            base.text_bright,
            base.text_dim,
            base.accent,
            base.ok,
            base.warning,
            base.error,
        ];
        for (i, base_colour) in roles.into_iter().enumerate() {
            let n = v[OverrideBackground as usize + i].raw();
            words[i] = if n == INHERIT {
                pack(base_colour)
            } else {
                if reserved(super::rgb(n)) {
                    return Err(Status::ReservedColour);
                }
                n
            };
        }
        words[10] = raw(CornerRadius);
        words[11] = raw(WindowShadow);
        words[12] = if theme == super::Theme::HighContrast {
            0
        } else {
            raw(GlassMode)
        };
        words[13] = match raw(GlassTint) {
            n if n != INHERIT && reserved(super::rgb(n)) => return Err(Status::ReservedColour),
            INHERIT => words[1],
            n => n,
        };
        words[14] = raw(GlassOpacity);
        words[15] = raw(GlassStrength);
        words[16] = raw(GlassSurfaces);
        words[17] = u32::from(v[Language as usize] == Value::Language(super::Language::Swedish));
        let p = Self(words).palette();
        // A light theme leaves the terminal the console's colours; a dark one
        // colours it too, unless the theme says otherwise. High Contrast
        // always reaches the terminal.
        let follows = theme == super::Theme::HighContrast
            || match raw(TerminalColors) {
                0 => luminance(p.background) < luminance(p.text),
                n => n == 1,
            };
        let source = if follows { p } else { NIGHT };
        for (i, colour) in terminal_roles(&source).into_iter().enumerate() {
            let n = v[TerminalBackground as usize + i].raw();
            if n != INHERIT && reserved(super::rgb(n)) {
                return Err(Status::ReservedColour);
            }
            words[TERMINAL + i] = if n == INHERIT { pack(colour) } else { n };
        }
        let snapshot = Self(words);
        let minimum = if theme == super::Theme::HighContrast {
            70
        } else {
            45
        };
        let backgrounds = [p.background, p.surface, p.surface_raised];
        let inks = [
            p.text,
            p.text_bright,
            p.text_dim,
            p.accent,
            p.ok,
            p.warning,
            p.error,
            p.menu_hint(),
        ];
        for (i, fg) in inks.into_iter().enumerate() {
            for (j, bg) in backgrounds.into_iter().enumerate() {
                // Night keeps its inherited console hint exception. Its status
                // colours are used on the background. Menu hints use raised only.
                let required = match i {
                    7 => j == 2,
                    2 if theme == super::Theme::Night => j == 0 && raw(OverrideTextDim) != INHERIT,
                    4..=6 if theme == super::Theme::Night => j == 0,
                    _ => true,
                };
                if required && !meets_contrast(fg, bg, minimum) {
                    *failed |= 1 << (i * 3 + j);
                }
            }
        }
        let [ground, inks @ ..] = terminal_roles(&snapshot.terminal());
        for (i, ink) in inks.into_iter().enumerate() {
            // Night's inherited hint colour is below 4.5:1 also here. On a
            // background made for the terminal it must still reach 3:1.
            let hint =
                i == 2 && raw(TerminalTextDim) == INHERIT && source.text_dim == NIGHT.text_dim;
            let required = match hint {
                true if raw(TerminalBackground) == INHERIT => continue,
                true => 30,
                false => minimum,
            };
            if !meets_contrast(ink, ground, required) {
                *failed |= 1 << (24 + i);
            }
        }
        if *failed != 0 {
            return Err(Status::Contrast);
        }
        Ok(snapshot)
    }
    pub fn palette(&self) -> Palette {
        let c = |i: usize| super::rgb(self.0[i]);
        Palette {
            background: c(0),
            surface: c(1),
            surface_raised: c(2),
            text: c(3),
            text_bright: c(4),
            text_dim: c(5),
            accent: c(6),
            ok: c(7),
            warning: c(8),
            error: c(9),
        }
    }
    /// The terminal's colours. It has one background, so its surfaces are that.
    pub fn terminal(&self) -> Palette {
        let c = |i: usize| super::rgb(self.0[TERMINAL + i]);
        Palette {
            background: c(0),
            surface: c(0),
            surface_raised: c(0),
            text: c(1),
            text_bright: c(2),
            text_dim: c(3),
            accent: c(4),
            ok: c(5),
            warning: c(6),
            error: c(7),
        }
    }
    /// Effective style after inheritance and accessibility policy. Rendering
    /// stages use these fields without opening a settings file or parsing text.
    pub fn style(&self) -> Style {
        Style {
            corner_radius: self.0[10] as u8,
            window_shadow: self.0[11] != 0,
            wallpaper_glass: self.0[12] != 0,
            tint: super::rgb(self.0[13]),
            opacity: self.0[14] as u8,
            strength: self.0[15] as u8,
            surfaces: self.0[16] as u8,
        }
    }
    /// The desktop's language: never `Auto`.
    pub fn language(&self) -> Language {
        if self.0[17] == 1 {
            Language::Swedish
        } else {
            Language::English
        }
    }
    pub fn encode(self, revision: u64) -> [u8; SNAPSHOT_BYTES] {
        let mut bytes = [0; SNAPSHOT_BYTES];
        libtoren::wire::header(
            &mut bytes,
            super::PROTOCOL,
            super::VERSION,
            7,
            0,
            SNAPSHOT_BYTES - 16,
        )
        .expect("fixed theme reply");
        bytes[16..24].copy_from_slice(&revision.to_le_bytes());
        for (chunk, n) in bytes[24..].as_chunks_mut::<4>().0.iter_mut().zip(self.0) {
            chunk.copy_from_slice(&n.to_le_bytes());
        }
        bytes
    }
    fn decode(bytes: &[u8]) -> Result<(Self, u64), Error> {
        let packet = super::packet(bytes)?;
        if packet.op != 7 || bytes.len() != SNAPSHOT_BYTES {
            return Err(Error::InvalidArgument);
        }
        let mut words = [0; WORDS];
        for (dst, chunk) in words.iter_mut().zip(bytes[24..].as_chunks::<4>().0) {
            *dst = u32::from_le_bytes(*chunk);
        }
        if words[..10].iter().any(|n| *n >= INHERIT)
            || words[13] >= INHERIT
            || words[17] > 1
            || words[TERMINAL..].iter().any(|n| *n >= INHERIT)
        {
            return Err(Error::InvalidArgument);
        }
        for (key, n) in Key::ALL[Key::CornerRadius as usize..]
            .iter()
            .zip(&words[10..17])
        {
            Setting::decode(*key, *n).ok_or(Error::InvalidArgument)?;
        }
        Ok((
            Self(words),
            u64::from_le_bytes(bytes[16..24].try_into().unwrap()),
        ))
    }
}

impl Client {
    pub fn appearance(self, deadline: Deadline) -> Result<(Appearance, u64), ClientError> {
        let mut bytes = [0; SNAPSHOT_BYTES];
        libtoren::wire::header(&mut bytes, super::PROTOCOL, super::VERSION, 5, 0, 0)
            .map_err(|_| Error::InvalidArgument)?;
        let mut m = Message::new(&mut bytes)?;
        m.set_len(16)?;
        self.0.call(&mut m, deadline)?;
        if m.caps().next().is_some() {
            for h in m.caps() {
                let _ = h.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        Ok(Appearance::decode(m.bytes())?)
    }
}

/// The startup read and then the sole watcher publish complete snapshots.
/// Even sequence numbers identify committed states. No lock is held during IPC.
pub struct ThemeCache {
    sequence: AtomicU32,
    words: [AtomicU32; WORDS],
}
impl ThemeCache {
    pub const fn empty() -> Self {
        Self {
            sequence: AtomicU32::new(0),
            words: [const { AtomicU32::new(0) }; WORDS],
        }
    }
    pub fn generation(&self) -> u32 {
        self.sequence.load(SeqCst)
    }
    /// Only the initial loader and its successor (the watcher) may publish.
    pub fn publish(&self, value: Appearance) {
        let seq = self.generation();
        if seq != 0 && self.read() == value {
            return;
        }
        self.sequence.store(seq | 1, SeqCst);
        for (dst, n) in self.words.iter().zip(value.0) {
            dst.store(n, SeqCst);
        }
        self.sequence.store(seq.wrapping_add(2).max(2), SeqCst);
    }
    pub fn read(&self) -> Appearance {
        loop {
            let seq = self.generation();
            if seq == 0 {
                return Appearance([
                    pack(NIGHT.background),
                    pack(NIGHT.surface),
                    pack(NIGHT.surface_raised),
                    pack(NIGHT.text),
                    pack(NIGHT.text_bright),
                    pack(NIGHT.text_dim),
                    pack(NIGHT.accent),
                    pack(NIGHT.ok),
                    pack(NIGHT.warning),
                    pack(NIGHT.error),
                    12,
                    1,
                    1,
                    pack(NIGHT.surface),
                    70,
                    1,
                    15,
                    0,
                    pack(NIGHT.background),
                    pack(NIGHT.text),
                    pack(NIGHT.text_bright),
                    pack(NIGHT.text_dim),
                    pack(NIGHT.accent),
                    pack(NIGHT.ok),
                    pack(NIGHT.warning),
                    pack(NIGHT.error),
                ]);
            }
            if seq & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let snap = Appearance(core::array::from_fn(|i| self.words[i].load(SeqCst)));
            if self.generation() == seq {
                return snap;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consistent_snapshot_and_authority() {
        use crate::{Authority, BUFFER, Request};
        let cache = ThemeCache::empty();
        let mut values = defaults();
        assert_eq!(cache.read(), Appearance::resolve(&values).unwrap());
        for req in [Request::Snapshot, Request::ResetTheme] {
            let mut buf = [0; BUFFER];
            let len = req.write(&mut buf).unwrap();
            assert_eq!(Request::decode(&buf[..len]), Ok(req));
            assert!(req.authorize(Authority::General).is_ok());
            assert!(req.authorize(Authority::Desktop).is_err());
            assert_eq!(
                req.authorize(Authority::Read).is_ok(),
                req == Request::Snapshot
            );
        }
        values[Key::GlassTint as usize] = Key::GlassTint.parse("#123456").unwrap();
        values[Key::GlassOpacity as usize] = Key::GlassOpacity.parse("95").unwrap();
        values[Key::WindowShadow as usize] = Value::Appearance(Setting(Key::WindowShadow, 0));
        values[Key::CornerRadius as usize] = Key::CornerRadius.parse("9").unwrap();
        let a = Appearance::resolve(&values).unwrap();
        cache.publish(a);
        let style = cache.read().style();
        assert_eq!(style.opacity, 90);
        assert_eq!(style.tint, super::super::rgb(0x123456));
        assert_eq!(style.corner_radius, 9);
        assert!(!style.window_shadow);
        let seq = cache.generation();
        cache.publish(a);
        assert_eq!(cache.generation(), seq);
        values[Key::Theme as usize] = Value::Theme(Theme::HighContrast);
        let hc = Appearance::resolve(&values).unwrap();
        assert!(!hc.style().wallpaper_glass);
        assert_eq!(
            values[Key::GlassMode as usize],
            Key::GlassMode.default_value()
        );
        let mut bad = a.encode(2);
        bad[24 + 10 * 4] = 17;
        assert!(Appearance::decode(&bad).is_err());
    }
    #[test]
    fn a_light_theme_leaves_the_terminal_dark() {
        let look = |settings: &[(Key, &str)]| {
            let mut v = defaults();
            for (k, text) in settings {
                v[*k as usize] = k.parse(text).unwrap();
            }
            Appearance::resolve(&v)
        };
        let ground = |settings: &[(Key, &str)]| look(settings).map(|a| a.terminal().background);
        let (day, high) = ((Key::Theme, "day"), (Key::Theme, "high-contrast"));
        let mode = |text| (Key::TerminalColors, text);
        let rgb = super::super::rgb;
        // The console's colours by default, in Night and in Day.
        assert_eq!(ground(&[]), Ok(NIGHT.background));
        let a = look(&[day]).unwrap();
        assert_eq!(terminal_roles(&a.terminal()), terminal_roles(&NIGHT));
        assert_eq!(a.palette(), crate::DAY);
        assert_eq!(ground(&[day, mode("theme")]), Ok(crate::DAY.background));
        // A dark theme from before these keys colours the terminal as it did.
        let amber = (Key::OverrideBackground, "#14110D");
        assert_eq!(ground(&[amber]), Ok(rgb(0x14110D)));
        assert_eq!(ground(&[amber, mode("console")]), Ok(NIGHT.background));
        // Night made light by hand counts as light.
        let mut light = [(Key::Theme, "night"); 10];
        for (i, slot) in light.iter_mut().enumerate() {
            let colour = if i < 3 { "#FFFFFF" } else { "#000000" };
            *slot = (Key::ALL[Key::OverrideBackground as usize + i], colour);
        }
        assert_eq!(ground(&light), Ok(NIGHT.background));
        // The terminal's own colours, checked against its own background.
        let own = |text| (Key::TerminalBackground, text);
        assert_eq!(ground(&[day, own("#000000")]), Ok([0; 3]));
        assert_eq!(ground(&[day, own("#FFFFFF")]), Err(Status::Contrast));
        assert_eq!(ground(&[own("#303848")]), Err(Status::Contrast));
        assert_eq!(
            ground(&[(Key::TerminalAccent, "#D89A45")]),
            Err(Status::ReservedColour)
        );
        // High Contrast also holds in the terminal.
        assert_eq!(ground(&[high, mode("console")]), Ok([0; 3]));
        let grey = (Key::TerminalText, "#808080");
        assert_eq!(ground(&[high, grey]), Err(Status::Contrast));
    }
    #[test]
    fn bundles_and_wire() {
        for t in Theme::ALL {
            let mut v = defaults();
            v[Key::Theme as usize] = Value::Theme(t);
            let a = Appearance::resolve(&v).unwrap();
            assert_eq!(a.palette(), *t.palette());
            assert_eq!(a.0[12], u32::from(t != Theme::HighContrast));
            let bytes = a.encode(27);
            assert_eq!(Appearance::decode(&bytes), Ok((a, 27)));
            assert!(Appearance::decode(&bytes[..95]).is_err());
        }
    }
    #[test]
    fn perceptual_marker_margin() {
        // Adjacent sRGB codes straddle the threshold in reference OKLab.
        assert!(!reserved([217, 193, 69])); // 0.100120
        assert!(reserved([217, 192, 69])); // 0.097530
        for colour in ["#E8A33C", "#FFB000", "#D99A45"] {
            for key in [Key::OverrideAccent, Key::GlassTint] {
                let mut v = defaults();
                v[key as usize] = key.parse(colour).unwrap();
                assert_eq!(Appearance::resolve(&v), Err(Status::ReservedColour));
            }
        }
        // No colour of a bundled theme looks like the system's, not even a warning.
        for theme in Theme::ALL {
            for colour in terminal_roles(theme.palette()) {
                assert!(!reserved(colour), "{theme:?} {colour:?}");
            }
        }
    }
    #[test]
    fn numeric_bounds_and_roles() {
        for (k, text, expected) in [
            (Key::CornerRadius, "-1", 0),
            (Key::CornerRadius, "24", 16),
            (Key::GlassOpacity, "0", 55),
            (Key::GlassOpacity, "99", 90),
            (Key::GlassSurfaces, "[\"dock\",\"titlebars\"]", 18),
        ] {
            assert_eq!(k.parse(text).unwrap().raw(), expected);
        }
        assert!(Key::GlassSurfaces.parse("[\"dock\",\"dock\"]").is_none());
        assert!(Key::GlassMode.parse("gpu").is_none());
        let mut v = defaults();
        for (s, status) in [
            ("#D99A45", Status::ReservedColour),
            ("#D89A45", Status::ReservedColour),
            ("#10141C", Status::Contrast),
        ] {
            v[Key::OverrideAccent as usize] = Key::OverrideAccent.parse(s).unwrap();
            assert_eq!(Appearance::resolve(&v), Err(status));
        }
        v[Key::OverrideAccent as usize] = Key::OverrideAccent.parse("#FFCC33").unwrap();
        assert_eq!(
            Appearance::resolve(&v).unwrap().palette().accent,
            super::super::rgb(0xffcc33)
        );
        reset_theme(&mut v);
        assert_eq!(v, defaults());
    }
}

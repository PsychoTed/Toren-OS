// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use libtoren::{Deadline, Endpoint, Error, Message, wire::Packet};
pub use toren_time::{Zone, local as local_zone};

pub mod import;
pub mod logs;
pub mod reader;
mod theme_file;
pub use theme_file::*;
mod pins;
mod protection;
pub mod theme_text;
mod trial;
pub use pins::{MAX_PINS, PinCache, Pins};
pub use protection::*;
pub use trial::*;
mod appearance;
pub use appearance::*;

pub const SCHEMA: u32 = 1;
const PROTOCOL: u16 = 5;
const VERSION: u16 = 1;
pub const MAX_BATCH: usize = 27; // Base theme plus every style key.
pub const BUFFER: usize = 16 + 8 * MAX_BATCH + pins::MAX_TEXT;
pub const REPLY_BYTES: usize = 32;
pub const MAX_WATCH_NS: u64 = 10_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Key {
    Language = 0,
    Theme = 1,
    LayoutLocked = 2,
    RepeatDelay = 3,
    ClockPosition = 4,
    AppsButtonPosition = 5,
    ClockLook = 6,
    TrayPosition = 7,
    UsagePosition = 8,
    DockPosition = 9,
    DisplayScale = 10,
    AutoHide = 11,
    OverrideBackground = 12,
    OverrideSurface = 13,
    OverrideSurfaceRaised = 14,
    OverrideText = 15,
    OverrideTextBright = 16,
    OverrideTextDim = 17,
    OverrideAccent = 18,
    OverrideOk = 19,
    OverrideWarning = 20,
    OverrideError = 21,
    CornerRadius = 22,
    WindowShadow = 23,
    GlassMode = 24,
    GlassTint = 25,
    GlassOpacity = 26,
    GlassStrength = 27,
    GlassSurfaces = 28,
    MenuHoverDelay = 29,
    DockPins = 30,
    HardwareLog = 31,
    TimeZone = 32,
    HardwareClock = 33,
    Keymap = 34,
    TerminalColors = 35,
    TerminalBackground = 36,
    TerminalText = 37,
    TerminalTextBright = 38,
    TerminalTextDim = 39,
    TerminalAccent = 40,
    TerminalOk = 41,
    TerminalWarning = 42,
    TerminalError = 43,
    DisplayResolution = 44,
    NetworkCards = 45,
    SoundVolume = 46,
    SoundMuted = 47,
    SecurityThreads = 48,
    SecurityBarrier = 49,
    SecurityBranches = 50,
    UpdatesCheck = 51,
}

/// A movable desktop component (ADR-0028 section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Clock,
    AppsButton,
    Tray,
    Usage,
    Dock,
}

impl Component {
    pub const ALL: [Self; 5] = [
        Self::Clock,
        Self::AppsButton,
        Self::Tray,
        Self::Usage,
        Self::Dock,
    ];

    /// The settings key that stores this component's placement.
    pub const fn key(self) -> Key {
        match self {
            Self::Clock => Key::ClockPosition,
            Self::AppsButton => Key::AppsButtonPosition,
            Self::Tray => Key::TrayPosition,
            Self::Usage => Key::UsagePosition,
            Self::Dock => Key::DockPosition,
        }
    }
}

/// Fractions of the output are stored in ten-thousandths.
pub const FRACTION: u16 = 10_000;

/// Where a component sits on one output. `Free` stores the component's
/// centre as a fraction of the output, so a layout survives a mode change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Docked,
    Free { x: u16, y: u16 },
}

impl Placement {
    pub fn valid(self) -> bool {
        match self {
            Self::Docked => true,
            Self::Free { x, y } => x <= FRACTION && y <= FRACTION,
        }
    }

    fn raw(self) -> u32 {
        match self {
            Self::Docked => 0,
            Self::Free { x, y } => (u32::from(y + 1) << 16) | u32::from(x),
        }
    }

    fn from_raw(raw: u32) -> Option<Self> {
        if raw == 0 {
            return Some(Self::Docked);
        }
        let x = raw as u16;
        let y = ((raw >> 16) as u16).checked_sub(1)?;
        Some(Self::Free { x, y }).filter(|placement| placement.valid())
    }

    fn parse(text: &str) -> Option<Self> {
        if text == "docked" {
            return Some(Self::Docked);
        }
        let (x, y) = text.split_once(',')?;
        Some(Self::Free {
            x: fraction(x)?,
            y: fraction(y)?,
        })
    }
}

/// Parse `0.dddd` or `1.0000` exactly: four decimals, no sign or spaces.
fn fraction(text: &str) -> Option<u16> {
    let (whole, part) = text.split_once('.')?;
    if part.len() != 4 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let part: u16 = part.parse().ok()?;
    match whole {
        "0" => Some(part),
        "1" if part == 0 => Some(FRACTION),
        _ => None,
    }
}

/// Per-component appearance. Only the clock has a look so far; the Apps
/// button keeps its raised button so it always stays recognisable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Panel,
    Transparent,
}

/// When the desktop components hide (`desktop.autohide`, issue #491).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoHide {
    /// Always shown; maximized windows stay between the component rows.
    Off,
    /// Hidden while the top window is maximized; a maximized window then
    /// fills the output, and the components come back over it on demand.
    Maximized,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    System,
    User,
    Desktop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Swedish,
    /// Not chosen: the one from the boot menu or the installation, and English on the desktop.
    Auto,
}

/// `input.keymap`: the keyboard layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keymap {
    /// Not chosen: the one from the boot menu or the installation.
    Auto,
    Us,
    Swedish,
}

impl Keymap {
    /// The kernel's and `toren-keymap`'s name for the layout; `None` when the user has not
    /// chosen one.
    pub const fn code(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Us => Some("us"),
            Self::Swedish => Some("se"),
        }
    }

    const ALL: [Self; 3] = [Self::Auto, Self::Us, Self::Swedish];
}

/// Whether a network card that the computer cannot fully shield is used (ADR-0067, the amendment). Kept only in
/// `toren/boot.conf`, which the kernel reads before the disk is unlocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkCards {
    /// Toren was not started from a disk it is installed on, so there is nowhere to keep it. Nobody can choose this.
    Unknown,
    All,
    /// Only a card that reaches nothing but its driver's memory.
    Shielded,
}

/// What the computer's own clock (the RTC) shows (ADR-0057). Toren never sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareClock {
    Utc,
    /// The time of the user's zone, as Windows keeps it.
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Night,
    Day,
    HighContrast,
}

mod night;
mod palette_bytes;
use night::rgb;
pub use night::{NIGHT, Palette};

/// The colour of system dialogs' frame and marker (ADR-0070). No theme and
/// no app of Toren's own may use it or a colour close to it.
pub const SYSTEM_GOLD: [u8; 3] = rgb(0xD99A45);

impl Palette {
    /// Missing entries should recede while remaining readable on raised menus.
    /// Night's console hint colour alone falls short of AA on this surface.
    pub fn menu_hint(&self) -> [u8; 3] {
        core::array::from_fn(|i| {
            ((3 * u16::from(self.text[i]) + u16::from(self.text_dim[i])) / 4) as u8
        })
    }
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Night, Self::Day, Self::HighContrast];

    /// The name used in settings files and shell commands.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Night => "night",
            Self::Day => "day",
            Self::HighContrast => "high-contrast",
        }
    }

    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Day,
            2 => Self::HighContrast,
            _ => Self::Night,
        }
    }

    /// The bundled, read-only palette of this theme.
    pub const fn palette(self) -> &'static Palette {
        match self {
            Self::Night => &NIGHT,
            Self::Day => &DAY,
            Self::HighContrast => &HIGH_CONTRAST,
        }
    }
}

/// Toren Day: every text role meets WCAG AA (4.5:1) on `background`,
/// `surface` and `surface_raised`.
pub const DAY: Palette = Palette {
    background: rgb(0xF4F5F7),
    surface: rgb(0xFFFFFF),
    surface_raised: rgb(0xDBEAFE),
    text: rgb(0x1F2937),
    text_bright: rgb(0x111827),
    text_dim: rgb(0x4B5563),
    accent: rgb(0x155E75),
    ok: rgb(0x166534),
    warning: rgb(0x854D0E),
    error: rgb(0xB91C1C),
};

/// High Contrast: every text role at least 7:1 on every surface.
pub const HIGH_CONTRAST: Palette = Palette {
    background: rgb(0x000000),
    surface: rgb(0x000000),
    surface_raised: rgb(0x00205C),
    text: rgb(0xFFFFFF),
    text_bright: rgb(0xFFFFFF),
    text_dim: rgb(0xE0E0E0),
    accent: rgb(0x00FFFF),
    ok: rgb(0x00FF66),
    warning: rgb(0xFFE000),
    error: rgb(0xFF9999),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Language(Language),
    Theme(Theme),
    LayoutLocked(bool),
    /// `system.hardware_log`: whether the hardware log is on after a start.
    HardwareLog(bool),
    /// `locale.timezone`: the zone whose time is shown.
    TimeZone(Zone),
    HardwareClock(HardwareClock),
    NetworkCards(NetworkCards),
    Threads(Threads),
    Barrier(Barrier),
    Branches(Branches),
    /// Whether Toren looks for updates by itself (ADR-0058).
    UpdatesCheck(bool),
    /// `sound.volume`, in percent: how loud sound is after a start (docs/SOUND.md).
    SoundVolume(u8),
    /// `sound.muted`: whether it is off after a start.
    SoundMuted(bool),
    Keymap(Keymap),
    RepeatDelay(u16),
    MenuHoverDelay(u16),
    DockPins(Pins),
    Position(Component, Placement),
    ClockLook(Look),
    /// `display.scale`: percent, or `Scale::AUTO` (chosen from the screen).
    Scale(Scale),
    /// `display.resolution`: how much of the screen's own resolution the desktop is drawn in.
    Resolution(Resolution),
    AutoHide(AutoHide),
    Appearance(Setting),
}

/// The desktop scale in percent (ADR-0033 section 8): `auto`, or one of
/// [`Scale::STEPS`]. Whole percents only: the settings format has no floats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale(u16);

impl Scale {
    pub const AUTO: Self = Self(0);
    pub const STEPS: [u16; 5] = [100, 125, 150, 175, 200];

    pub const fn percent(percent: u16) -> Option<Self> {
        match percent {
            100 | 125 | 150 | 175 | 200 => Some(Self(percent)),
            _ => None,
        }
    }

    fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::AUTO),
            raw if raw <= u32::from(u16::MAX) => Self::percent(raw as u16),
            _ => None,
        }
    }

    pub const fn is_auto(self) -> bool {
        self.0 == 0
    }

    /// The percent, unless it is chosen from the screen.
    pub const fn fixed(self) -> Option<u16> {
        match self.0 {
            0 => None,
            percent => Some(percent),
        }
    }

    /// The percent to draw at on a screen of `width` x `height` pixels and
    /// `size_cm` (0 = unknown, from EDID).
    pub fn resolve(self, width: u32, height: u32, size_cm: (u8, u8)) -> u16 {
        if self.is_auto() {
            auto_scale(width, height, size_cm)
        } else {
            self.0
        }
    }
}

/// The drawing resolution: the desktop is drawn in this many percent of the screen's own columns and
/// rows, and enlarged to the whole screen. The screen's mode stays the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolution(u16);

impl Resolution {
    pub const FULL: Self = Self(100);
    /// Three quarters is not among them: enlarging it takes longer than drawing all of the screen.
    pub const STEPS: [u16; 3] = [100, 67, 50];

    pub const fn percent(percent: u16) -> Option<Self> {
        match percent {
            100 | 67 | 50 => Some(Self(percent)),
            _ => None,
        }
    }

    /// The columns or rows to draw for `length` of the screen's: 3840 x 2160 gives 2560 x 1440 and
    /// 1920 x 1080.
    pub const fn of(self, length: u32) -> u32 {
        let (part, whole) = self.ratio();
        (length as u64 * part as u64).div_ceil(whole as u64) as u32
    }

    /// So many columns drawn for so many of the screen's.
    pub const fn ratio(self) -> (u32, u32) {
        match self.0 {
            67 => (2, 3),
            50 => (1, 2),
            _ => (1, 1),
        }
    }
}

/// The automatic scale (ADR-0033 section 8): from pixel density when EDID
/// gives the panel size, else from the resolution alone.
///
/// Density steps aim at desk and laptop distance: about 96-140 dpi stays at
/// 100 %, a 1080p 10.6-inch tablet (~208 dpi) gets 125 %, very dense panels
/// more. A panel wider than 100 cm is a television seen from a sofa, where
/// density says nothing: it scales by resolution like an unknown screen.
pub fn auto_scale(width: u32, height: u32, (width_cm, height_cm): (u8, u8)) -> u16 {
    let long = width.max(height);
    let short = width.min(height);
    let by_resolution = match short {
        0..=1200 => 100,
        1201..=1600 => 125,
        1601..=2000 => 150,
        _ => 200,
    };
    if width_cm == 0 || height_cm == 0 || width_cm > 100 {
        return by_resolution;
    }
    // Dots per inch along the longer edge: pixels / (cm / 2.54).
    let long_cm = u32::from(width_cm.max(height_cm));
    let dpi = long * 254 / (long_cm * 100);
    match dpi {
        0..=150 => 100,
        151..=230 => 125,
        231..=270 => 150,
        271..=310 => 175,
        _ => 200,
    }
}

impl Key {
    pub const ALL: [Self; 52] = [
        Self::Language,
        Self::Theme,
        Self::LayoutLocked,
        Self::RepeatDelay,
        Self::ClockPosition,
        Self::AppsButtonPosition,
        Self::ClockLook,
        Self::TrayPosition,
        Self::UsagePosition,
        Self::DockPosition,
        Self::DisplayScale,
        Self::AutoHide,
        Self::OverrideBackground,
        Self::OverrideSurface,
        Self::OverrideSurfaceRaised,
        Self::OverrideText,
        Self::OverrideTextBright,
        Self::OverrideTextDim,
        Self::OverrideAccent,
        Self::OverrideOk,
        Self::OverrideWarning,
        Self::OverrideError,
        Self::CornerRadius,
        Self::WindowShadow,
        Self::GlassMode,
        Self::GlassTint,
        Self::GlassOpacity,
        Self::GlassStrength,
        Self::GlassSurfaces,
        Self::MenuHoverDelay,
        Self::DockPins,
        Self::HardwareLog,
        Self::TimeZone,
        Self::HardwareClock,
        Self::Keymap,
        Self::TerminalColors,
        Self::TerminalBackground,
        Self::TerminalText,
        Self::TerminalTextBright,
        Self::TerminalTextDim,
        Self::TerminalAccent,
        Self::TerminalOk,
        Self::TerminalWarning,
        Self::TerminalError,
        Self::DisplayResolution,
        Self::NetworkCards,
        Self::SoundVolume,
        Self::SoundMuted,
        Self::SecurityThreads,
        Self::SecurityBarrier,
        Self::SecurityBranches,
        Self::UpdatesCheck,
    ];

    /// The component whose placement this key stores.
    const fn component(self) -> Option<Component> {
        match self {
            Self::ClockPosition => Some(Component::Clock),
            Self::AppsButtonPosition => Some(Component::AppsButton),
            Self::TrayPosition => Some(Component::Tray),
            Self::UsagePosition => Some(Component::Usage),
            Self::DockPosition => Some(Component::Dock),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Language => "locale.language",
            Self::Theme => "theme.selected",
            Self::LayoutLocked => "desktop.layout_locked",
            Self::HardwareLog => "system.hardware_log",
            Self::TimeZone => "locale.timezone",
            Self::HardwareClock => "system.hardware_clock",
            Self::NetworkCards => "network.cards",
            Self::SecurityThreads => "security.threads",
            Self::SecurityBarrier => "security.barrier",
            Self::SecurityBranches => "security.branches",
            Self::UpdatesCheck => "updates.check",
            Self::SoundVolume => "sound.volume",
            Self::SoundMuted => "sound.muted",
            Self::Keymap => "input.keymap",
            Self::DockPins => "desktop.dock.pins",
            Self::MenuHoverDelay => "menu.hover_delay_ms",
            Self::RepeatDelay => "input.repeat_delay_ms",
            // Layouts are keyed by output ID. The boot framebuffer is the
            // only output the display ABI reports, and it is `primary`.
            Self::ClockPosition => "desktop.primary.clock.position",
            Self::AppsButtonPosition => "desktop.primary.apps_button.position",
            Self::ClockLook => "desktop.clock.look",
            Self::TrayPosition => "desktop.primary.tray.position",
            Self::UsagePosition => "desktop.primary.usage.position",
            Self::DockPosition => "desktop.primary.dock.position",
            Self::DisplayScale => "display.scale",
            Self::DisplayResolution => "display.resolution",
            Self::AutoHide => "desktop.autohide",
            Self::OverrideBackground => "theme.override.background",
            Self::OverrideSurface => "theme.override.surface",
            Self::OverrideSurfaceRaised => "theme.override.surface_raised",
            Self::OverrideText => "theme.override.text",
            Self::OverrideTextBright => "theme.override.text_bright",
            Self::OverrideTextDim => "theme.override.text_dim",
            Self::OverrideAccent => "theme.override.accent",
            Self::OverrideOk => "theme.override.ok",
            Self::OverrideWarning => "theme.override.warning",
            Self::OverrideError => "theme.override.error",
            Self::CornerRadius => "theme.corner_radius",
            Self::WindowShadow => "theme.window_shadow",
            Self::GlassMode => "theme.glass.mode",
            Self::GlassTint => "theme.glass.tint",
            Self::GlassOpacity => "theme.glass.opacity",
            Self::GlassStrength => "theme.glass.strength",
            Self::GlassSurfaces => "theme.glass.surfaces",
            Self::TerminalColors => "theme.terminal.colors",
            Self::TerminalBackground => "theme.terminal.background",
            Self::TerminalText => "theme.terminal.text",
            Self::TerminalTextBright => "theme.terminal.text_bright",
            Self::TerminalTextDim => "theme.terminal.text_dim",
            Self::TerminalAccent => "theme.terminal.accent",
            Self::TerminalOk => "theme.terminal.ok",
            Self::TerminalWarning => "theme.terminal.warning",
            Self::TerminalError => "theme.terminal.error",
        }
    }

    /// Values stored as quoted strings in the settings files.
    pub fn quoted(self) -> bool {
        !matches!(
            self,
            Self::LayoutLocked
                | Self::HardwareLog
                | Self::UpdatesCheck
                | Self::SoundVolume
                | Self::SoundMuted
                | Self::RepeatDelay
                | Self::MenuHoverDelay
                | Self::CornerRadius
                | Self::WindowShadow
                | Self::GlassOpacity
                | Self::GlassSurfaces
        )
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.name() == name)
    }

    pub fn scope(self) -> Scope {
        match self {
            Self::Language
            | Self::HardwareLog
            | Self::UpdatesCheck
            | Self::TimeZone
            | Self::HardwareClock
            | Self::NetworkCards
            | Self::SecurityThreads
            | Self::SecurityBarrier
            | Self::SecurityBranches
            | Self::Keymap => Scope::System,
            Self::LayoutLocked
            | Self::ClockPosition
            | Self::AppsButtonPosition
            | Self::ClockLook
            | Self::TrayPosition
            | Self::UsagePosition
            | Self::DockPosition
            | Self::AutoHide => Scope::Desktop,
            _ => Scope::User,
        }
    }

    pub const fn default_value(self) -> Value {
        match self {
            Self::Language => Value::Language(Language::Auto),
            Self::Keymap => Value::Keymap(Keymap::Auto),
            Self::Theme => Value::Theme(Theme::Night),
            Self::LayoutLocked => Value::LayoutLocked(false),
            // While Toren is in development (ADR-0046).
            Self::HardwareLog => Value::HardwareLog(true),
            Self::TimeZone => Value::TimeZone(Zone::UTC),
            Self::HardwareClock => Value::HardwareClock(HardwareClock::Utc),
            Self::NetworkCards => Value::NetworkCards(NetworkCards::Unknown),
            Self::SecurityThreads => Value::Threads(Threads::Unknown),
            Self::SecurityBarrier => Value::Barrier(Barrier::Unknown),
            Self::SecurityBranches => Value::Branches(Branches::Unknown),
            // The installer asks.
            Self::UpdatesCheck => Value::UpdatesCheck(false),
            Self::SoundVolume => Value::SoundVolume(60),
            Self::SoundMuted => Value::SoundMuted(false),
            Self::DockPins => Value::DockPins(Pins::DEFAULT),
            Self::MenuHoverDelay => Value::MenuHoverDelay(200),
            Self::RepeatDelay => Value::RepeatDelay(400),
            Self::ClockLook => Value::ClockLook(Look::Panel),
            Self::ClockPosition => Value::Position(Component::Clock, Placement::Docked),
            Self::AppsButtonPosition => Value::Position(Component::AppsButton, Placement::Docked),
            Self::TrayPosition => Value::Position(Component::Tray, Placement::Docked),
            Self::UsagePosition => Value::Position(Component::Usage, Placement::Docked),
            Self::DockPosition => Value::Position(Component::Dock, Placement::Docked),
            Self::DisplayScale => Value::Scale(Scale::AUTO),
            Self::DisplayResolution => Value::Resolution(Resolution::FULL),
            Self::AutoHide => Value::AutoHide(AutoHide::Off),
            key => Value::Appearance(Setting::default_for(key)),
        }
    }

    fn decode(number: u32) -> Option<Self> {
        Self::ALL.get(number as usize).copied()
    }

    fn value(self, raw: u32) -> Option<Value> {
        Some(match (self, raw) {
            (Self::Language, 0) => Value::Language(Language::English),
            (Self::Language, 1) => Value::Language(Language::Swedish),
            (Self::Language, 2) => Value::Language(Language::Auto),
            (Self::Keymap, raw) => Value::Keymap(*Keymap::ALL.get(raw as usize)?),
            (Self::Theme, 0) => Value::Theme(Theme::Night),
            (Self::Theme, 1) => Value::Theme(Theme::Day),
            (Self::Theme, 2) => Value::Theme(Theme::HighContrast),
            (Self::LayoutLocked, 0 | 1) => Value::LayoutLocked(raw == 1),
            (Self::HardwareLog, 0 | 1) => Value::HardwareLog(raw == 1),
            (Self::TimeZone, raw) => Value::TimeZone(Zone::from_raw(raw.try_into().ok()?)?),
            (Self::HardwareClock, 0) => Value::HardwareClock(HardwareClock::Utc),
            (Self::HardwareClock, 1) => Value::HardwareClock(HardwareClock::Local),
            (Self::NetworkCards, 0) => Value::NetworkCards(NetworkCards::Unknown),
            (Self::NetworkCards, 1) => Value::NetworkCards(NetworkCards::All),
            (Self::NetworkCards, 2) => Value::NetworkCards(NetworkCards::Shielded),
            (Self::SecurityThreads, 0) => Value::Threads(Threads::Unknown),
            (Self::SecurityThreads, 1) => Value::Threads(Threads::One),
            (Self::SecurityThreads, 2) => Value::Threads(Threads::Apart),
            (Self::SecurityThreads, 3) => Value::Threads(Threads::Guard),
            (Self::SecurityThreads, 4) => Value::Threads(Threads::Shared),
            (Self::SecurityBarrier, 0) => Value::Barrier(Barrier::Unknown),
            (Self::SecurityBarrier, 1) => Value::Barrier(Barrier::On),
            (Self::SecurityBarrier, 2) => Value::Barrier(Barrier::Off),
            (Self::UpdatesCheck, 0 | 1) => Value::UpdatesCheck(raw == 1),
            (Self::SecurityBranches, 0) => Value::Branches(Branches::Unknown),
            (Self::SecurityBranches, 1) => Value::Branches(Branches::All),
            (Self::SecurityBranches, 2) => Value::Branches(Branches::Guard),
            (Self::SecurityBranches, 3) => Value::Branches(Branches::Off),
            (Self::SoundVolume, 0..=100) => Value::SoundVolume(raw as u8),
            (Self::SoundMuted, 0 | 1) => Value::SoundMuted(raw == 1),
            (key, _) if key.component().is_some() => {
                Value::Position(key.component()?, Placement::from_raw(raw)?)
            }
            (Self::ClockLook, 0) => Value::ClockLook(Look::Panel),
            (Self::ClockLook, 1) => Value::ClockLook(Look::Transparent),

            (Self::MenuHoverDelay, 150..=250) => Value::MenuHoverDelay(raw as u16),
            (Self::RepeatDelay, 100..=2000) => Value::RepeatDelay(raw as u16),
            (Self::DisplayScale, raw) => Value::Scale(Scale::from_raw(raw)?),
            (Self::DisplayResolution, raw) => {
                Value::Resolution(Resolution::percent(raw.try_into().ok()?)?)
            }
            (Self::AutoHide, 0) => Value::AutoHide(AutoHide::Off),
            (Self::AutoHide, 1) => Value::AutoHide(AutoHide::Maximized),
            (key, _) if key.is_style() => Value::Appearance(Setting::decode(key, raw)?),
            _ => return None,
        })
    }

    pub fn parse(self, text: &str) -> Option<Value> {
        if self.is_style() {
            return Setting::parse(self, text).map(Value::Appearance);
        }
        let raw = match (self, text) {
            (Self::Language, "en") | (Self::Theme, "night") => 0,
            (Self::Language, "sv") | (Self::Theme, "day") => 1,
            (
                Self::LayoutLocked | Self::HardwareLog | Self::SoundMuted | Self::UpdatesCheck,
                "false",
            ) => 0,
            (
                Self::LayoutLocked | Self::HardwareLog | Self::SoundMuted | Self::UpdatesCheck,
                "true",
            ) => 1,
            (Self::Theme, "high-contrast") | (Self::Language, "auto") => 2,
            (Self::Keymap, name) => Keymap::ALL
                .iter()
                .position(|map| map.code().unwrap_or("auto") == name)?
                as u32,
            (Self::TimeZone, name) => Zone::from_name(name)?.raw().into(),
            (Self::HardwareClock, "utc") => 0,
            (Self::HardwareClock, "local") => 1,
            (Self::NetworkCards, "all") => 1,
            (Self::NetworkCards, "shielded") => 2,
            (Self::SecurityThreads, "one") => 1,
            (Self::SecurityThreads, "apart") => 2,
            (Self::SecurityThreads, "guard") => 3,
            (Self::SecurityThreads, "shared") => 4,
            (Self::SecurityBarrier, "on") => 1,
            (Self::SecurityBarrier, "off") => 2,
            (Self::SecurityBranches, "all") => 1,
            (Self::SecurityBranches, "guard") => 2,
            (Self::SecurityBranches, "off") => 3,
            (key, position) if key.component().is_some() => Placement::parse(position)?.raw(),
            (Self::ClockLook, "panel") => 0,
            (Self::ClockLook, "transparent") => 1,
            (Self::DockPins, list) => return Pins::parse(list, false).map(Value::DockPins),
            (Self::RepeatDelay | Self::MenuHoverDelay | Self::SoundVolume, number) => {
                number.parse().ok()?
            }
            (Self::DisplayScale, "auto") => 0,
            (Self::AutoHide, "off") => 0,
            (Self::AutoHide, "maximized") => 1,
            (Self::DisplayScale | Self::DisplayResolution, percent) if percent != "0" => {
                u32::from(percent.trim_end_matches('%').parse::<u16>().ok()?)
            }
            _ => return None,
        };
        self.value(raw)
    }
}

impl Value {
    pub fn key(self) -> Key {
        match self {
            Self::Language(_) => Key::Language,
            Self::Theme(_) => Key::Theme,
            Self::LayoutLocked(_) => Key::LayoutLocked,
            Self::HardwareLog(_) => Key::HardwareLog,
            Self::TimeZone(_) => Key::TimeZone,
            Self::HardwareClock(_) => Key::HardwareClock,
            Self::NetworkCards(_) => Key::NetworkCards,
            Self::Threads(_) => Key::SecurityThreads,
            Self::Barrier(_) => Key::SecurityBarrier,
            Self::Branches(_) => Key::SecurityBranches,
            Self::UpdatesCheck(_) => Key::UpdatesCheck,
            Self::SoundVolume(_) => Key::SoundVolume,
            Self::SoundMuted(_) => Key::SoundMuted,
            Self::Keymap(_) => Key::Keymap,
            Self::DockPins(_) => Key::DockPins,
            Self::MenuHoverDelay(_) => Key::MenuHoverDelay,
            Self::RepeatDelay(_) => Key::RepeatDelay,
            Self::Position(component, _) => component.key(),
            Self::ClockLook(_) => Key::ClockLook,
            Self::Scale(_) => Key::DisplayScale,
            Self::Resolution(_) => Key::DisplayResolution,
            Self::AutoHide(_) => Key::AutoHide,
            Self::Appearance(v) => v.key(),
        }
    }

    fn raw(self) -> u32 {
        match self {
            Self::Language(language) => language as u32,
            Self::Theme(theme) => theme as u32,
            Self::LayoutLocked(on)
            | Self::HardwareLog(on)
            | Self::SoundMuted(on)
            | Self::UpdatesCheck(on) => u32::from(on),
            Self::TimeZone(zone) => zone.raw().into(),
            Self::HardwareClock(clock) => clock as u32,
            Self::NetworkCards(cards) => cards as u32,
            Self::Threads(threads) => threads as u32,
            Self::Barrier(barrier) => barrier as u32,
            Self::Branches(who) => who as u32,
            Self::SoundVolume(percent) => percent.into(),
            Self::Keymap(map) => map as u32,
            Self::DockPins(_) => unreachable!("text setting"),
            Self::RepeatDelay(ms) | Self::MenuHoverDelay(ms) => u32::from(ms),
            Self::Position(_, placement) => placement.raw(),
            Self::ClockLook(look) => look as u32,
            Self::Scale(Scale(percent)) | Self::Resolution(Resolution(percent)) => {
                u32::from(percent)
            }
            Self::AutoHide(mode) => mode as u32,
            Self::Appearance(v) => v.raw(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Language(Language::English) => text.write_str("en"),
            Self::Language(Language::Swedish) => text.write_str("sv"),
            Self::Language(Language::Auto) => text.write_str("auto"),
            Self::Keymap(map) => text.write_str(map.code().unwrap_or("auto")),
            Self::Appearance(v) => v.fmt(text),
            Self::Theme(Theme::Night) => text.write_str("night"),
            Self::Theme(Theme::Day) => text.write_str("day"),
            Self::Theme(Theme::HighContrast) => text.write_str("high-contrast"),
            Self::LayoutLocked(value)
            | Self::HardwareLog(value)
            | Self::SoundMuted(value)
            | Self::UpdatesCheck(value) => value.fmt(text),
            Self::TimeZone(zone) => text.write_str(zone.name()),
            Self::HardwareClock(HardwareClock::Utc) => text.write_str("utc"),
            Self::HardwareClock(HardwareClock::Local) => text.write_str("local"),
            Self::NetworkCards(NetworkCards::Unknown) => text.write_str("unknown"),
            Self::NetworkCards(NetworkCards::All) => text.write_str("all"),
            Self::NetworkCards(NetworkCards::Shielded) => text.write_str("shielded"),
            Self::Threads(Threads::Unknown)
            | Self::Barrier(Barrier::Unknown)
            | Self::Branches(Branches::Unknown) => text.write_str("unknown"),
            Self::Threads(Threads::Guard) => text.write_str("guard"),
            Self::Threads(Threads::One) => text.write_str("one"),
            Self::Threads(Threads::Apart) => text.write_str("apart"),
            Self::Threads(Threads::Shared) => text.write_str("shared"),
            Self::Barrier(Barrier::On) => text.write_str("on"),
            Self::Barrier(Barrier::Off) => text.write_str("off"),
            Self::Branches(Branches::All) => text.write_str("all"),
            Self::Branches(Branches::Guard) => text.write_str("guard"),
            Self::Branches(Branches::Off) => text.write_str("off"),
            Self::SoundVolume(percent) => percent.fmt(text),
            Self::DockPins(pins) => pins.fmt(text),
            Self::RepeatDelay(value) | Self::MenuHoverDelay(value) => value.fmt(text),
            Self::Position(_, Placement::Docked) => text.write_str("docked"),
            Self::Position(_, Placement::Free { x, y }) => {
                let part = |value: u16| (value / FRACTION, value % FRACTION);
                let ((xw, xp), (yw, yp)) = (part(*x), part(*y));
                write!(text, "{xw}.{xp:04},{yw}.{yp:04}")
            }
            Self::ClockLook(Look::Panel) => text.write_str("panel"),
            Self::ClockLook(Look::Transparent) => text.write_str("transparent"),
            Self::Scale(scale) if scale.is_auto() => text.write_str("auto"),
            Self::Scale(Scale(percent)) | Self::Resolution(Resolution(percent)) => {
                percent.fmt(text)
            }
            Self::AutoHide(AutoHide::Off) => text.write_str("off"),
            Self::AutoHide(AutoHide::Maximized) => text.write_str("maximized"),
        }
    }
}

/// Which endpoint a request came in on: the endpoint is the authority
/// (a call carries no sender identity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// `settings`: get, watch and set system and user settings (the
    /// shell, the compositor).
    General,
    /// `settings-desktop`: the desktop layout, the managed compositor only.
    Desktop,
    /// `settings-read`: get and watch only (apps, the terminal window).
    Read,
    /// `settings-import`: save one checked theme under a new name, list the
    /// saved ones and start a timed trial of one, never keep it (the theme
    /// import worker, ADR-0043).
    Import,
}

/// Nonempty, unique keys in one file. Constructed identically on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Batch {
    values: [Value; MAX_BATCH],
    len: usize,
}
impl Batch {
    pub fn new(input: &[Value]) -> Result<Self, Error> {
        let first = input.first().ok_or(Error::InvalidArgument)?;
        if input.len() > MAX_BATCH {
            return Err(Error::InvalidArgument);
        }
        for (i, &v) in input.iter().enumerate() {
            if v.key().scope() != first.key().scope()
                || input[..i].iter().any(|prev| prev.key() == v.key())
                || (!matches!(v, Value::DockPins(_)) && v.key().value(v.raw()) != Some(v))
            {
                return Err(Error::InvalidArgument);
            }
        }
        let mut values = [*first; MAX_BATCH];
        values[..input.len()].copy_from_slice(input);
        Ok(Self {
            values,
            len: input.len(),
        })
    }
    pub fn values(&self) -> &[Value] {
        &self.values[..self.len]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Bounded inline storage keeps IPC allocation-free in the guest.
#[allow(clippy::large_enum_variant)]
pub enum Request {
    ImportTheme(ThemeId, [u8; reader::SIZE]),
    ThemeList(u32),
    ThemeFile(ThemeOp, ThemeId),
    Snapshot,
    ResetTheme,
    /// Show a bundled theme for [`TRIAL_NS`] without saving it.
    TryTheme(Theme),
    /// Show the desktop at this scale or resolution for [`TRIAL_NS`] without saving it.
    TryDisplay(Value),
    /// End the trial: save what it shows, or go back at once.
    EndTrial {
        keep: bool,
    },
    /// The running trial.
    Trial,
    /// The changes that wait until the user allows less protection.
    Asked,
    /// The user allowed exactly these.
    Allow(Changes),
    Get(Key),
    Set(Value),
    SetBatch(Batch),
    Watch {
        after: u64,
        until: u64,
    },
}

/// The key and the value of a setting of the screen that can be on trial.
fn display_bytes(value: Value) -> [u8; 8] {
    (u64::from(value.raw()) << 32 | value.key() as u64).to_le_bytes()
}

fn display_value(bytes: &[u8]) -> Option<Value> {
    let (key, raw) = bytes.split_first_chunk()?;
    let key = Key::decode(u32::from_le_bytes(*key))?;
    Tried::of(key).filter(|tried| *tried != Tried::Look)?;
    key.value(u32::from_le_bytes(raw.try_into().ok()?))
}

// A scalar occupies four bytes. DockPins uses a u32 byte count followed
// immediately by UTF-8. A batch can contain this key at most once.
fn write_value(value: Value, out: &mut [u8]) -> usize {
    if let Value::DockPins(pins) = value {
        let mut end = 4;
        for id in pins.ids() {
            if end > 4 {
                out[end] = b',';
                end += 1;
            }
            out[end..end + id.len()].copy_from_slice(id.as_bytes());
            end += id.len();
        }
        out[..4].copy_from_slice(&((end - 4) as u32).to_le_bytes());
        end
    } else {
        out[..4].copy_from_slice(&value.raw().to_le_bytes());
        4
    }
}

fn word(input: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(input.split_off(..4)?.try_into().ok()?))
}

fn read_value(key: Key, input: &mut &[u8]) -> Option<Value> {
    let n = word(input)?;
    if key == Key::DockPins {
        let text = core::str::from_utf8(input.split_off(..n as usize)?).ok()?;
        key.parse(text)
    } else {
        key.value(n)
    }
}

impl Request {
    /// The receiving endpoint determines the authority, never the request.
    pub fn authorize(self, authority: Authority) -> Result<Self, Error> {
        let desktop = authority == Authority::Desktop;
        let allowed = match self {
            // A theme or a scale can be shown for a moment, never kept.
            _ if authority == Authority::Import => matches!(
                self,
                Self::ImportTheme(..)
                    | Self::ThemeList(_)
                    | Self::ThemeFile(ThemeOp::Try, _)
                    | Self::TryTheme(_)
                    | Self::TryDisplay(_)
            ),
            Self::Snapshot => !desktop,
            // Only the compositor, which the password went through.
            Self::Asked | Self::Allow(_) => desktop,
            Self::ImportTheme(..)
            | Self::ThemeList(_)
            | Self::ThemeFile(..)
            | Self::ResetTheme
            | Self::TryTheme(_)
            | Self::TryDisplay(_)
            | Self::EndTrial { .. }
            | Self::Trial => authority == Authority::General,
            Self::SetBatch(batch) => Self::Set(batch.values()[0]).authorize(authority).is_ok(),
            Self::Set(_) if authority == Authority::Read => false,
            Self::Set(value) => (value.key().scope() == Scope::Desktop) == desktop,
            Self::Get(key) => !desktop || key.scope() == Scope::Desktop,
            Self::Watch { .. } => !desktop,
        };
        allowed.then_some(self).ok_or(Error::InvalidArgument)
    }

    fn op(self) -> u32 {
        match self {
            Self::ThemeFile(..) => 9,
            Self::ThemeList(_) => 11,
            Self::ImportTheme(..) => 13,
            Self::Snapshot => 5,
            Self::ResetTheme => 6,
            Self::TryTheme(_) => 14,
            Self::EndTrial { .. } => 15,
            Self::Trial => 16,
            Self::TryDisplay(_) => 18,
            Self::Asked => 19,
            Self::Allow(_) => 20,
            Self::Get(_) => 1,
            Self::Set(_) => 2,
            Self::SetBatch(_) => 8,
            Self::Watch { .. } => 3,
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let packet = packet(bytes)?;
        match (packet.op, packet.payload) {
            (13, data) => {
                let (record, name) = data
                    .split_first_chunk::<{ reader::SIZE }>()
                    .ok_or(Error::InvalidArgument)?;
                let id = core::str::from_utf8(name)
                    .ok()
                    .and_then(ThemeId::new)
                    .ok_or(Error::InvalidArgument)?;
                Ok(Self::ImportTheme(id, *record))
            }
            (11, cursor) => Ok(Self::ThemeList(u32::from_le_bytes(
                cursor.try_into().map_err(|_| Error::InvalidArgument)?,
            ))),
            (9, [op, id @ ..]) => Ok(Self::ThemeFile(
                ThemeOp::decode(*op).ok_or(Error::InvalidArgument)?,
                core::str::from_utf8(id)
                    .ok()
                    .and_then(ThemeId::new)
                    .ok_or(Error::InvalidArgument)?,
            )),
            (5, []) => Ok(Self::Snapshot),
            (6, []) => Ok(Self::ResetTheme),
            (14, [raw]) => Theme::ALL
                .into_iter()
                .find(|theme| *theme as u8 == *raw)
                .map(Self::TryTheme)
                .ok_or(Error::InvalidArgument),
            (15, [keep @ (0 | 1)]) => Ok(Self::EndTrial { keep: *keep == 1 }),
            (16, []) => Ok(Self::Trial),
            (19, []) => Ok(Self::Asked),
            (20, raw) => Changes::read(raw)
                .map(Self::Allow)
                .ok_or(Error::InvalidArgument),
            (18, raw) => display_value(raw)
                .map(Self::TryDisplay)
                .ok_or(Error::InvalidArgument),
            (1, [a, b, c, d]) => Key::decode(u32::from_le_bytes([*a, *b, *c, *d]))
                .map(Self::Get)
                .ok_or(Error::InvalidArgument),
            (op @ (2 | 8), mut payload) => {
                let mut values = [Value::Theme(Theme::Night); MAX_BATCH];
                let mut count = 0;
                while !payload.is_empty() {
                    let slot = values.get_mut(count).ok_or(Error::InvalidArgument)?;
                    let key = word(&mut payload)
                        .and_then(Key::decode)
                        .ok_or(Error::InvalidArgument)?;
                    *slot = read_value(key, &mut payload).ok_or(Error::InvalidArgument)?;
                    count += 1;
                }
                if op == 2 {
                    return (count == 1)
                        .then_some(Self::Set(values[0]))
                        .ok_or(Error::InvalidArgument);
                }
                Batch::new(&values[..count]).map(Self::SetBatch)
            }
            (3, payload) if payload.len() == 16 => Ok(Self::Watch {
                after: u64::from_le_bytes(payload[..8].try_into().unwrap()),
                until: u64::from_le_bytes(payload[8..].try_into().unwrap()),
            }),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        let len = match self {
            Self::ImportTheme(id, record) => {
                let name = id.name().as_bytes();
                let end = 16 + record.len();
                buf[16..end].copy_from_slice(&record);
                buf[end..end + name.len()].copy_from_slice(name);
                record.len() + name.len()
            }
            Self::ThemeList(cursor) => {
                buf[16..20].copy_from_slice(&cursor.to_le_bytes());
                4
            }
            Self::ThemeFile(op, id) => {
                let name = id.name().as_bytes();
                buf[16] = op.code();
                buf[17..17 + name.len()].copy_from_slice(name);
                1 + name.len()
            }
            Self::Snapshot | Self::ResetTheme | Self::Trial | Self::Asked => 0,
            Self::Allow(changes) => changes.write(&mut buf[16..]),
            Self::TryTheme(theme) => {
                buf[16] = theme as u8;
                1
            }
            Self::TryDisplay(value) => {
                buf[16..24].copy_from_slice(&display_bytes(value));
                8
            }
            Self::EndTrial { keep } => {
                buf[16] = u8::from(keep);
                1
            }
            Self::Get(key) => {
                buf[16..20].copy_from_slice(&(key as u32).to_le_bytes());
                4
            }
            Self::SetBatch(batch) => {
                let mut end = 16;
                for &v in batch.values() {
                    buf[end..end + 4].copy_from_slice(&(v.key() as u32).to_le_bytes());
                    end += 4;
                    end += write_value(v, &mut buf[end..]);
                }
                end - 16
            }
            Self::Set(value) => {
                if let Value::Position(_, placement) = value
                    && !placement.valid()
                {
                    return Err(Error::InvalidArgument);
                }
                buf[16..20].copy_from_slice(&(value.key() as u32).to_le_bytes());
                4 + write_value(value, &mut buf[20..])
            }
            Self::Watch { after, until } => {
                buf[16..24].copy_from_slice(&after.to_le_bytes());
                buf[24..32].copy_from_slice(&until.to_le_bytes());
                16
            }
        };
        header(buf, self.op(), len)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    Ok = 0,
    Malformed = 1,
    Storage = 2,
    Busy = 3,
    Expired = 4,
    Contrast = 5,
    ReservedColour = 6,
    /// This is less protection. It waits until the user allows it behind Ctrl+Alt+Del.
    Asks = 7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: Status,
    pub revision: u64,
    pub value: Option<Value>,
}

impl Reply {
    pub fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        buf[16..20].copy_from_slice(&(self.status as u32).to_le_bytes());
        buf[20..28].copy_from_slice(&self.revision.to_le_bytes());
        let len = if let Some(value) = self.value {
            12 + write_value(value, &mut buf[28..])
        } else {
            12
        };
        header(buf, 4, len)
    }

    fn decode(bytes: &[u8], key: Option<Key>) -> Result<Self, Error> {
        let packet = packet(bytes)?;
        if packet.op != 4 || packet.payload.len() < 12 {
            return Err(Error::InvalidArgument);
        }
        let p = packet.payload;
        let status = match u32::from_le_bytes(p[..4].try_into().unwrap()) {
            0 => Status::Ok,
            1 => Status::Malformed,
            2 => Status::Storage,
            3 => Status::Busy,
            4 => Status::Expired,
            5 => Status::Contrast,
            6 => Status::ReservedColour,
            7 => Status::Asks,
            _ => return Err(Error::InvalidArgument),
        };
        let mut tail = &p[12..];
        let value = match (key, status) {
            (Some(key), Status::Ok) => {
                Some(read_value(key, &mut tail).ok_or(Error::InvalidArgument)?)
            }
            _ => None,
        };
        if !tail.is_empty() {
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            status,
            revision: u64::from_le_bytes(p[4..12].try_into().unwrap()),
            value,
        })
    }
}

fn packet(bytes: &[u8]) -> Result<Packet<'_>, Error> {
    let packet = Packet::decode(bytes).map_err(|_| Error::InvalidArgument)?;
    if packet.protocol == PROTOCOL && packet.version == VERSION && packet.flags == 0 {
        Ok(packet)
    } else {
        Err(Error::InvalidArgument)
    }
}

fn header(buf: &mut [u8; BUFFER], op: u32, len: usize) -> Result<usize, Error> {
    libtoren::wire::header(buf, PROTOCOL, VERSION, op, 0, len).map_err(|_| Error::InvalidArgument)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientError {
    Ipc(Error),
    Service(Status),
}

impl From<Error> for ClientError {
    fn from(error: Error) -> Self {
        Self::Ipc(error)
    }
}

#[derive(Clone, Copy)]
pub struct Client(pub Endpoint);

impl Client {
    /// Read the user's time zone, for [`local_zone`] in this whole program. Without an answer it
    /// stays as it was.
    pub fn load_zone(self, deadline: Deadline) {
        if let Ok((Value::TimeZone(zone), _)) = self.get(Key::TimeZone, deadline) {
            toren_time::set_local(zone);
        }
    }

    pub fn get(self, key: Key, deadline: Deadline) -> Result<(Value, u64), ClientError> {
        let reply = self.call(Request::Get(key), Some(key), deadline)?;
        Ok((reply.value.ok_or(Error::InvalidArgument)?, reply.revision))
    }

    pub fn reset_theme(self, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self.call(Request::ResetTheme, None, deadline)?.revision)
    }

    pub fn set_batch(self, batch: Batch, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self
            .call(Request::SetBatch(batch), None, deadline)?
            .revision)
    }

    /// The user allowed these behind Ctrl+Alt+Del (`settings-desktop`).
    pub fn allow(self, changes: Changes, deadline: Deadline) -> Result<(), ClientError> {
        self.call(Request::Allow(changes), None, deadline).map(drop)
    }

    pub fn set(self, value: Value, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self.call(Request::Set(value), None, deadline)?.revision)
    }

    /// Wait for a new revision with one IPC call. The absolute deadline
    /// must be within MAX_WATCH_NS of the server's current monotonic time.
    pub fn watch(self, revision: u64, until: u64) -> Result<u64, ClientError> {
        Ok(self
            .call(
                Request::Watch {
                    after: revision,
                    until,
                },
                None,
                Deadline::At(until),
            )?
            .revision)
    }

    fn call(
        self,
        request: Request,
        key: Option<Key>,
        deadline: Deadline,
    ) -> Result<Reply, ClientError> {
        let mut bytes = [0; BUFFER];
        let len = request.write(&mut bytes)?;
        let mut message = Message::new(&mut bytes)?;
        message.set_len(len)?;
        self.0.call(&mut message, deadline)?;
        if message.caps().next().is_some() {
            for handle in message.caps() {
                let _ = handle.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        let reply = Reply::decode(message.bytes(), key)?;
        if reply.status == Status::Ok {
            Ok(reply)
        } else {
            Err(ClientError::Service(reply.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(rgb: [u8; 3]) -> f64 {
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
    }

    fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn a_volume_is_a_whole_percent() {
        for (text, volume) in [("0", 0), ("60", 60), ("100", 100)] {
            assert_eq!(
                Key::SoundVolume.parse(text),
                Some(Value::SoundVolume(volume))
            );
        }
        for wrong in ["101", "-1", "", "loud", "4294967356"] {
            assert_eq!(Key::SoundVolume.parse(wrong), None);
        }
    }

    #[test]
    fn bundled_themes_meet_their_contrast_promise() {
        // Toren Night is ADR-0016, which promises contrast on the console
        // background only, and keeps text_dim (3.8:1) for hints.
        for (theme, minimum) in [
            (Theme::Night, 4.5),
            (Theme::Day, 4.5),
            (Theme::HighContrast, 7.0),
        ] {
            let p = theme.palette();
            assert!(contrast(p.menu_hint(), p.surface_raised) >= minimum);
            assert!(contrast(p.text, p.surface_raised) >= minimum);
            for (role, colour) in [
                ("text", p.text),
                ("text_bright", p.text_bright),
                ("text_dim", p.text_dim),
                ("accent", p.accent),
                ("ok", p.ok),
                ("warning", p.warning),
                ("error", p.error),
            ] {
                for (ground, back) in [
                    ("background", p.background),
                    ("surface", p.surface),
                    ("surface_raised", p.surface_raised),
                ] {
                    let ratio = contrast(colour, back);
                    assert_eq!(
                        meets_contrast(colour, back, (minimum * 10.0) as u8),
                        ratio >= minimum
                    );
                    let exempt =
                        theme == Theme::Night && (role == "text_dim" || ground != "background");
                    assert!(
                        exempt || ratio >= minimum,
                        "{} {role} on {ground}: {ratio:.2}",
                        theme.name()
                    );
                }
            }
        }
    }

    #[test]
    fn theme_names_parse_back() {
        for theme in Theme::ALL {
            assert_eq!(Key::Theme.parse(theme.name()), Some(Value::Theme(theme)));
            assert_eq!(Theme::from_raw(theme as u8), theme);
        }
    }

    #[test]
    fn component_positions_have_distinct_docked_and_floating_encodings() {
        let mut bytes = [0; BUFFER];
        for component in Component::ALL {
            for placement in [
                Placement::Docked,
                Placement::Free { x: 0, y: 0 },
                Placement::Free {
                    x: FRACTION,
                    y: FRACTION,
                },
            ] {
                let request = Request::Set(Value::Position(component, placement));
                let len = request.write(&mut bytes).unwrap();
                assert_eq!(Request::decode(&bytes[..len]), Ok(request));
                assert!(request.authorize(Authority::General).is_err());
                assert!(request.authorize(Authority::Read).is_err());
                assert_eq!(request.authorize(Authority::Desktop), Ok(request));
            }
            for outside in [
                Placement::Free {
                    x: FRACTION + 1,
                    y: 0,
                },
                Placement::Free {
                    x: 0,
                    y: FRACTION + 1,
                },
                Placement::Free {
                    x: u16::MAX,
                    y: u16::MAX - 1,
                },
            ] {
                let request = Request::Set(Value::Position(component, outside));
                assert!(request.write(&mut bytes).is_err());
            }
        }
        // A forged raw value past the output is rejected on decode.
        assert!(Key::ClockPosition.value((2 << 16) | 10_001).is_none());
        assert!(Key::ClockPosition.value(10_000).is_none());
    }

    #[test]
    fn display_scale_parses_steps_and_auto_only() {
        let key = Key::DisplayScale;
        assert_eq!(key.parse("auto"), Some(Value::Scale(Scale::AUTO)));
        assert_eq!(key.parse("125"), Scale::percent(125).map(Value::Scale));
        assert_eq!(key.parse("150%"), Scale::percent(150).map(Value::Scale));
        for bad in ["0", "90", "120", "250", "1.25", "", "-100"] {
            assert_eq!(key.parse(bad), None, "{bad}");
        }
        assert_eq!(key.value(0), Some(Value::Scale(Scale::AUTO)));
        assert_eq!(key.value(175), Scale::percent(175).map(Value::Scale));
        assert_eq!(key.value(99), None);
        assert_eq!(key.default_value(), Value::Scale(Scale::AUTO));
    }

    #[test]
    fn a_resolution_is_a_part_of_the_screen() {
        let key = Key::DisplayResolution;
        assert_eq!(key.default_value(), Value::Resolution(Resolution::FULL));
        for (text, width, height) in [("100", 3840, 2160), ("67%", 2560, 1440), ("50", 1920, 1080)]
        {
            let Some(Value::Resolution(part)) = key.parse(text) else {
                panic!("{text}");
            };
            assert_eq!((part.of(3840), part.of(2160)), (width, height), "{text}");
        }
        assert_eq!(Resolution::percent(50).unwrap().of(1367), 684);
        for bad in ["0", "auto", "101", "75", "33", "-50", ""] {
            assert_eq!(key.parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn auto_scale_follows_density_or_resolution() {
        // Surface Pro 2: 1920x1080 on 10.6 inches (23 x 13 cm in EDID).
        assert_eq!(auto_scale(1920, 1080, (23, 13)), 125);
        // A 15.6-inch 1080p laptop and a 24-inch 1080p monitor.
        assert_eq!(auto_scale(1920, 1080, (34, 19)), 100);
        assert_eq!(auto_scale(1920, 1080, (53, 30)), 100);
        // A 13-inch 2560x1600 laptop (~227 dpi) and a 14-inch 3K panel.
        assert_eq!(auto_scale(2560, 1600, (29, 18)), 125);
        assert_eq!(auto_scale(2880, 1800, (30, 19)), 150);
        // A 65-inch 4K television: too big for density, scales by resolution.
        assert_eq!(auto_scale(3840, 2160, (143, 80)), 200);
        // No EDID.
        assert_eq!(auto_scale(1024, 768, (0, 0)), 100);
        assert_eq!(auto_scale(1920, 1080, (0, 0)), 100);
        assert_eq!(auto_scale(2560, 1440, (0, 0)), 125);
        assert_eq!(auto_scale(3840, 2160, (0, 0)), 200);
        assert_eq!(
            Scale::percent(150).unwrap().resolve(3840, 2160, (0, 0)),
            150
        );
    }

    #[test]
    fn positions_and_looks_round_trip_as_text() {
        for (key, text) in [
            (Key::ClockPosition, "docked"),
            (Key::ClockPosition, "0.0200,0.9600"),
            (Key::AppsButtonPosition, "1.0000,0.0000"),
            (Key::AppsButtonPosition, "0.0007,0.5000"),
            (Key::TrayPosition, "docked"),
            (Key::UsagePosition, "0.5000,0.0200"),
            (Key::DockPosition, "0.5000,1.0000"),
            (Key::ClockLook, "panel"),
            (Key::ClockLook, "transparent"),
            (Key::AutoHide, "off"),
            (Key::AutoHide, "maximized"),
        ] {
            let value = key.parse(text).unwrap();
            assert_eq!(value.key(), key);
            let mut out = [0u8; 32];
            let mut cursor = Cursor(&mut out, 0);
            fmt::write(&mut cursor, format_args!("{value}")).unwrap();
            let len = cursor.1;
            assert_eq!(&out[..len], text.as_bytes());
        }
        for bad in [
            "0.02,0.96",
            "1.0001,0.5000",
            "2.0000,0.0000",
            "-0.0100,0.5000",
            "0.0200, 0.9600",
            "0.0200",
            "+0.020,0.9600",
            "4096,8",
        ] {
            assert!(Key::ClockPosition.parse(bad).is_none(), "{bad}");
        }
        assert!(Key::ClockLook.parse("docked").is_none());
        for bad in ["on", "always", "true", "1", ""] {
            assert!(Key::AutoHide.parse(bad).is_none(), "{bad}");
        }
        assert_eq!(Key::AutoHide.value(2), None);
        assert_eq!(
            Key::AutoHide.default_value(),
            Value::AutoHide(AutoHide::Off)
        );
        // A desktop setting: only the managed compositor writes it.
        let set = Request::Set(Value::AutoHide(AutoHide::Maximized));
        assert!(set.authorize(Authority::General).is_err());
        assert_eq!(set.authorize(Authority::Desktop), Ok(set));
    }

    struct Cursor<'a>(&'a mut [u8], usize);

    impl fmt::Write for Cursor<'_> {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            let end = self.1 + text.len();
            self.0
                .get_mut(self.1..end)
                .ok_or(fmt::Error)?
                .copy_from_slice(text.as_bytes());
            self.1 = end;
            Ok(())
        }
    }

    #[test]
    fn desktop_writes_require_the_scoped_endpoint() {
        let desktop = Request::Set(Value::LayoutLocked(true));
        let general = Request::Set(Value::Theme(Theme::Day));
        assert!(desktop.authorize(Authority::General).is_err());
        assert_eq!(desktop.authorize(Authority::Desktop), Ok(desktop));
        assert!(general.authorize(Authority::Desktop).is_err());
        assert_eq!(general.authorize(Authority::General), Ok(general));
        assert!(
            Request::Get(Key::Theme)
                .authorize(Authority::Desktop)
                .is_err()
        );
        assert!(
            Request::Watch { after: 0, until: 1 }
                .authorize(Authority::Desktop)
                .is_err()
        );
    }

    #[test]
    fn the_read_endpoint_never_sets() {
        // GUI-082: apps follow the theme and language but cannot change them.
        let watch = Request::Watch { after: 0, until: 1 };
        for request in [Request::Get(Key::Theme), Request::Get(Key::Language), watch] {
            assert_eq!(request.authorize(Authority::Read), Ok(request));
        }
        for value in [
            Value::Theme(Theme::Day),
            Value::Language(Language::Swedish),
            Value::LayoutLocked(true),
            Value::RepeatDelay(500),
        ] {
            assert!(Request::Set(value).authorize(Authority::Read).is_err());
        }
    }

    #[test]
    fn text_pins_in_set_batch_and_reply() {
        for text in ["", "calculator,terminal"] {
            let value = Key::DockPins.parse(text).unwrap();
            let mut buf = [0; BUFFER];
            let len = Request::Set(value).write(&mut buf).unwrap();
            assert_eq!(&buf[24..len], text.as_bytes());
            assert_eq!(Request::decode(&buf[..len]), Ok(Request::Set(value)));
            buf[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(Request::decode(&buf[..len]).is_err());
            let req = Request::SetBatch(Batch::new(&[value, Value::Theme(Theme::Day)]).unwrap());
            let len = req.write(&mut buf).unwrap();
            assert_eq!(Request::decode(&buf[..len]), Ok(req));
            let reply = Reply {
                status: Status::Ok,
                revision: 7,
                value: Some(value),
            };
            let len = reply.write(&mut buf).unwrap();
            assert_eq!(&buf[32..len], text.as_bytes());
            assert_eq!(Reply::decode(&buf[..len], Some(Key::DockPins)), Ok(reply));
        }
    }

    #[test]
    fn highest_installed_ids_round_trip_in_order() {
        extern crate std;
        // A stale dictionary would otherwise pass with only the original apps.
        if let Some(count) = option_env!("TOREN_MENU_TEST_COUNT") {
            assert_eq!(
                pins::IDS
                    .iter()
                    .filter(|id| id.starts_with("zz-menu-test-"))
                    .count(),
                count.parse::<usize>().unwrap()
            );
        }
        let ids = &pins::IDS[pins::IDS.len().saturating_sub(MAX_PINS)..];
        let text = ids.join(",");
        let value = Key::DockPins.parse(&text).unwrap();
        let mut buf = [0; BUFFER];
        let req = Request::Set(value);
        let len = req.write(&mut buf).unwrap();
        assert_eq!(&buf[24..len], text.as_bytes());
        assert_eq!(Request::decode(&buf[..len]), Ok(req));
        let mut full = [value; MAX_BATCH];
        for (i, key) in Key::ALL.into_iter().filter(|k| k.is_style()).enumerate() {
            full[i + 1] = key.default_value();
        }
        let batch = Request::SetBatch(Batch::new(&full).unwrap());
        let len = batch.write(&mut buf).unwrap();
        assert_eq!(len, 16 + 8 * MAX_BATCH + text.len());
        assert_eq!(Request::decode(&buf[..len]), Ok(batch));
        if ids.len() == MAX_PINS && !ids.contains(&"terminal") {
            assert!(
                Key::DockPins
                    .parse(&std::format!("{text},terminal"))
                    .is_none()
            );
        }
    }

    #[test]
    fn batch_protocol_and_authority() {
        let mut full = [Value::Theme(Theme::Day); MAX_BATCH];
        for (i, key) in Key::ALL.into_iter().filter(|k| k.is_style()).enumerate() {
            full[i + 1] = key.default_value();
        }
        let max = Request::SetBatch(Batch::new(&full).unwrap());
        let mut packet = [0; BUFFER];
        let len = max.write(&mut packet).unwrap();
        assert_eq!(len, 16 + 8 * MAX_BATCH);
        assert_eq!(Request::decode(&packet[..len]), Ok(max));
        let a = Value::Theme(Theme::Day);
        let b = Key::CornerRadius.default_value();
        assert!(Batch::new(&[]).is_err());
        assert!(Batch::new(&[a, a]).is_err());
        assert!(Batch::new(&[a, Key::Language.default_value()]).is_err());
        assert!(Batch::new(&[a, Value::LayoutLocked(true)]).is_err());
        let request = Request::SetBatch(Batch::new(&[a, b]).unwrap());
        assert!(request.authorize(Authority::General).is_ok());
        assert!(request.authorize(Authority::Read).is_err());
        assert!(request.authorize(Authority::Desktop).is_err());
        let mut buf = [0; BUFFER];
        let n = request.write(&mut buf).unwrap();
        assert_eq!(Request::decode(&buf[..n]), Ok(request));
        buf.copy_within(16..24, 24);
        assert!(Request::decode(&buf[..n]).is_err());
    }
    #[test]
    fn watch_carries_revision_and_absolute_deadline() {
        let mut buffer = [0; BUFFER];
        let watch = Request::Watch {
            after: 12,
            until: 300,
        };
        let len = watch.write(&mut buffer).unwrap();
        assert_eq!(Request::decode(&buffer[..len]), Ok(watch));
        assert!(Request::decode(&buffer[..len - 1]).is_err());
        let reply = Reply {
            status: Status::Ok,
            revision: 13,
            value: None,
        };
        let len = reply.write(&mut buffer).unwrap();
        assert_eq!(Reply::decode(&buffer[..len], None), Ok(reply));
    }

    #[test]
    fn typed_round_trips_and_out_of_scope_values() {
        let mut bytes = [0; BUFFER];
        for key in Key::ALL {
            let value = key.default_value();
            assert_eq!(Key::from_name(key.name()), Some(key));
            if key != Key::DockPins {
                assert_eq!(key.value(value.raw()), Some(value));
            }
            for request in [Request::Get(key), Request::Set(value)] {
                let len = request.write(&mut bytes).unwrap();
                assert_eq!(Request::decode(&bytes[..len]), Ok(request));
                assert!(Request::decode(&bytes[..len - 1]).is_err());
            }
        }
        assert_eq!(
            Key::HardwareLog.parse("false"),
            Some(Value::HardwareLog(false))
        );
        assert!(Key::HardwareLog.parse("off").is_none());
        // Never through the endpoint that apps have.
        let set = Request::Set(Value::HardwareLog(false));
        assert!(set.authorize(Authority::Read).is_err());
        assert_eq!(set.authorize(Authority::General), Ok(set));
        assert!(Key::RepeatDelay.parse("99").is_none());
        assert!(Key::Theme.parse("arbitrary-file.png").is_none());
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! The panel under the tray's loudspeaker: how loud everything is, and whether there is sound at all (docs/SOUND.md). No system
//! calls: those are in `volume_worker`, drawing is in `volume_paint`.
//!
//! As the Wi-Fi panel, the compositor draws it above every window, and it keeps the keys typed while it is open.
#![forbid(unsafe_code)]

use crate::components::{Output, TRUST_MARGIN};
use crate::{placement::Point, rect::Rect, sak::KeyEvent, tray::Sound};
use toren_keymap::{Key, Keyboard, Layout, Named};

#[allow(dead_code)] // The whole protocol; playing is left to the programs.
#[path = "../../sound-protocol.rs"]
pub mod protocol;
pub use protocol::Volume;

const WIDTH: u32 = 300;
const HEIGHT: u32 = 144;
const GAP: u32 = 4;
/// Of a step with the wheel or the arrow keys.
const STEP: u8 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Slider,
    /// Turns sound off or on.
    Switch,
    Panel,
    /// The icon, or anywhere else: closes the panel.
    Outside,
}

pub struct Panel {
    open: bool,
    changed: bool,
    /// The last answer: how loud, and whether there is something to play on. `None` before it, or if nobody answers.
    state: Option<(Volume, bool)>,
    /// What the user chose, until it is on its way.
    wish: Option<Volume>,
    pressed: Option<Hit>,
    keyboard: Keyboard,
    /// Keys that went down here: they come up here too, also when the panel is closed by then.
    captured: [u64; 8],
}

impl Panel {
    pub const fn new() -> Self {
        Self {
            open: false,
            changed: true,
            state: None,
            wish: None,
            pressed: None,
            keyboard: Keyboard::new(Layout::Us),
            captured: [0; 8],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether something that shows changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// `None`: there is nothing to set.
    pub fn volume(&self) -> Option<Volume> {
        self.state.filter(|state| state.1).map(|state| state.0)
    }

    /// For the icon.
    pub fn sign(&self) -> Sound {
        match self.volume() {
            None => Sound::Unknown,
            Some(volume) if volume.muted || volume.percent == 0 => Sound::Off,
            Some(_) => Sound::On,
        }
    }

    /// The line under the title, a message ID. The number goes behind the volume.
    pub fn line(&self) -> &'static str {
        match self.volume() {
            None => "volume-none",
            Some(volume) if volume.muted => "volume-off",
            Some(_) => "volume-now",
        }
    }

    pub fn pressed(&self) -> Option<Hit> {
        self.pressed
    }

    /// The slider's track, and how much of it is filled.
    pub fn slider(&self, Rect(x, y, width, _): Rect) -> Option<(Rect, u32)> {
        let track = Rect(x + 14, y + 62, width - 28, 6);
        self.volume()
            .map(|volume| (track, track.2 * u32::from(volume.percent) / 100))
    }

    /// The button and its message ID.
    pub fn switch(&self, Rect(x, y, width, height): Rect) -> Option<(Rect, &'static str)> {
        let label = if self.volume()?.muted {
            "volume-turn-on"
        } else {
            "volume-turn-off"
        };
        Some((Rect(x + 12, y + height - 34, width - 24, 24), label))
    }

    /// Where the panel is, if it is open: at the icon's tray, on the side with more room.
    pub fn place(&self, Rect(x, y, width, height): Rect, output: Output) -> Option<Rect> {
        if !self.open {
            return None;
        }
        let below = output.height.saturating_sub(y + height + 2 * GAP);
        let above = y.saturating_sub(TRUST_MARGIN + GAP);
        let (w, h) = (WIDTH.min(output.width), HEIGHT.min(output.height));
        let left = (x + width).saturating_sub(w).min(output.width - w);
        let top = if below >= above {
            y + height + GAP
        } else {
            y.saturating_sub(GAP + h)
        };
        Some(Rect(left, top.min(output.height - h), w, h))
    }

    // The user --------------------------------------------------------

    /// The user clicked the icon. `keyboard` knows which keys are down.
    pub fn open(&mut self, keyboard: Keyboard) {
        self.keyboard = keyboard;
        self.open = true;
        self.changed = true;
        self.pressed = None;
    }

    pub fn close(&mut self) {
        self.changed |= self.open;
        self.open = false;
        self.pressed = None;
    }

    /// The secure attention view opens: the keys that are down come up there.
    pub fn interrupt(&mut self) {
        self.close();
        self.captured = [0; 8];
    }

    fn set(&mut self, volume: Volume) {
        if let Some((now, true)) = &mut self.state
            && *now != volume
        {
            *now = volume;
            self.wish = Some(volume);
            self.changed = true;
        }
    }

    /// Louder or quieter by some steps. That also turns the sound on.
    pub fn step(&mut self, steps: i32) {
        if let Some(volume) = self.volume() {
            let percent = i32::from(volume.percent)
                .saturating_add(steps.saturating_mul(STEP.into()))
                .clamp(0, 100);
            self.set(Volume {
                percent: percent as u8,
                muted: false,
            });
        }
    }

    fn turn(&mut self) {
        if let Some(volume) = self.volume() {
            self.set(Volume {
                muted: !volume.muted,
                ..volume
            });
        }
    }

    fn slide(&mut self, panel: Rect, Point(x, _): Point) {
        if let Some((Rect(left, _, width, _), _)) = self.slider(panel) {
            let at = x.saturating_sub(left).min(width);
            let percent = ((at * 100 + width / 2) / width.max(1)).min(100) as u8;
            self.set(Volume {
                percent,
                muted: false,
            });
        }
    }

    pub fn hit(&self, panel: Rect, Point(x, y): Point) -> Hit {
        let at = |rect: Rect| rect.intersect(Rect(x, y, 1, 1)).is_some();
        if !at(panel) {
            return Hit::Outside;
        }
        // The track is thin: some room around it counts.
        if let Some((Rect(left, top, width, height), _)) = self.slider(panel)
            && at(Rect(left - 10, top - 10, width + 20, height + 20))
        {
            return Hit::Slider;
        }
        match self.switch(panel) {
            Some((rect, _)) if at(rect) => Hit::Switch,
            _ => Hit::Panel,
        }
    }

    /// The left button. `false`: it is not for the panel.
    pub fn button(&mut self, down: bool, panel: Option<Rect>, at: Point) -> bool {
        let Some(panel) = panel.filter(|_| self.open) else {
            return !down && self.pressed.take().is_some();
        };
        let hit = self.hit(panel, at);
        if down {
            self.pressed = Some(hit);
            self.changed = true;
            if hit == Hit::Slider {
                self.slide(panel, at);
            }
            return true;
        }
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        self.changed = true;
        match (pressed, hit) {
            (Hit::Outside, Hit::Outside) => self.close(),
            (Hit::Switch, Hit::Switch) => self.turn(),
            _ => {}
        }
        true
    }

    /// The pointer moved. While the button holds the slider, the volume goes along.
    pub fn follow(&mut self, panel: Option<Rect>, at: Point) {
        if self.pressed == Some(Hit::Slider)
            && let Some(panel) = panel
        {
            self.slide(panel, at);
        }
    }

    /// `false`: the pointer is neither over the panel nor over the icon.
    pub fn wheel(&mut self, steps: i32, panel: Option<Rect>, at: Point, on_icon: bool) -> bool {
        let over = panel.is_some_and(|panel| self.hit(panel, at) != Hit::Outside);
        if over || on_icon {
            self.step(steps);
        }
        over || on_icon
    }

    /// `false`: the key is not for the panel.
    pub fn key(&mut self, event: KeyEvent) -> bool {
        let bit = 1u64 << (event.scancode % 64);
        let key = self
            .open
            .then(|| self.keyboard.key(event.scancode, event.pressed))
            .flatten();
        let Some(word) = self.captured.get_mut(usize::from(event.scancode) / 64) else {
            return self.open;
        };
        let held = *word & bit != 0;
        if !event.pressed {
            *word &= !bit;
            return held;
        }
        if !self.open {
            // It repeats after the panel closed.
            return held;
        }
        *word |= bit;
        match key.map(|key| key.key) {
            Some(Key::Named(Named::Escape)) if !held => self.close(),
            Some(Key::Named(Named::Enter)) if !held => self.turn(),
            Some(Key::Named(Named::ArrowUp | Named::ArrowRight)) => self.step(1),
            Some(Key::Named(Named::ArrowDown | Named::ArrowLeft)) => self.step(-1),
            _ => {}
        }
        true
    }

    // The service -------------------------------------------------------

    /// What to tell the service, once.
    pub fn next(&mut self) -> Option<Volume> {
        self.wish.take()
    }

    /// What the service says. What the user chose since is newer.
    pub fn answered(&mut self, state: Option<(Volume, bool)>) {
        if self.wish.is_none() && self.pressed != Some(Hit::Slider) && self.state != state {
            self.state = state;
            self.changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Output = Output {
        width: 1024,
        height: 768,
    };
    const TRAY: Rect = Rect(900, 8, 104, 24);

    fn volume(percent: u8, muted: bool) -> Volume {
        Volume { percent, muted }
    }

    fn panel() -> (Panel, Rect) {
        let mut panel = Panel::new();
        panel.answered(Some((volume(60, false), true)));
        panel.open(Keyboard::new(Layout::Us));
        let place = panel.place(TRAY, OUTPUT).unwrap();
        (panel, place)
    }

    fn click(panel: &mut Panel, place: Rect, at: Point) {
        assert!(panel.button(true, Some(place), at));
        assert!(panel.button(false, Some(place), at));
    }

    #[test]
    fn the_panel_is_on_the_screen_beside_the_tray() {
        for tray in [TRAY, Rect(0, 740, 104, 24), Rect(500, 300, 104, 24)] {
            let (panel, _) = panel();
            let Rect(x, y, w, h) = panel.place(tray, OUTPUT).unwrap();
            assert!(x + w <= OUTPUT.width && y + h <= OUTPUT.height);
            assert!(Rect(x, y, w, h).intersect(tray).is_none());
        }
    }

    #[test]
    fn the_slider_follows_the_pointer() {
        let (mut panel, place) = panel();
        let (Rect(x, y, w, _), filled) = panel.slider(place).unwrap();
        assert_eq!(filled, w * 60 / 100);
        assert!(panel.button(true, Some(place), Point(x + w / 4, y)));
        assert_eq!(panel.next(), Some(volume(25, false)));
        assert_eq!(panel.next(), None);
        // Far outside, with the button still down.
        panel.follow(Some(place), Point(OUTPUT.width - 1, 700));
        assert_eq!(panel.next(), Some(volume(100, false)));
        panel.follow(Some(place), Point(0, 0));
        assert_eq!(panel.sign(), Sound::Off);
        // The old answer comes late, and does not move it back.
        panel.answered(Some((volume(25, false), true)));
        assert_eq!(panel.volume(), Some(volume(0, false)));
        assert!(panel.button(false, Some(place), Point(0, 0)));
        assert!(panel.is_open());
        assert_eq!(panel.next(), Some(volume(0, false)));
        panel.follow(Some(place), Point(x + w, y));
        assert_eq!(panel.next(), None);
    }

    #[test]
    fn sound_is_turned_off_and_on_and_keeps_its_volume() {
        let (mut panel, place) = panel();
        let (Rect(x, y, ..), label) = panel.switch(place).unwrap();
        assert_eq!(label, "volume-turn-off");
        click(&mut panel, place, Point(x + 5, y + 5));
        assert_eq!(panel.next(), Some(volume(60, true)));
        assert_eq!((panel.sign(), panel.line()), (Sound::Off, "volume-off"));
        click(&mut panel, place, Point(x + 5, y + 5));
        assert_eq!(panel.next(), Some(volume(60, false)));
        // The wheel over the icon works without the panel, and turns it on.
        click(&mut panel, place, Point(x + 5, y + 5));
        click(&mut panel, place, Point(1, 1));
        assert!(!panel.is_open());
        assert!(panel.wheel(2, None, Point(950, 12), true));
        assert_eq!(panel.next(), Some(volume(70, false)));
        assert!(!panel.wheel(2, None, Point(1, 12), false));
        panel.step(-100);
        assert_eq!(panel.next(), Some(volume(0, false)));
    }

    #[test]
    fn keys_belong_to_the_open_panel() {
        let (mut panel, _) = panel();
        let key = |panel: &mut Panel, scancode, pressed| panel.key(KeyEvent { scancode, pressed });
        const RIGHT: u16 = 0x14d;
        const ESCAPE: u16 = 0x01;
        assert!(key(&mut panel, RIGHT, true) && key(&mut panel, RIGHT, true));
        assert_eq!(panel.next(), Some(volume(70, false)));
        assert!(key(&mut panel, ESCAPE, true));
        assert!(!panel.is_open());
        assert!(key(&mut panel, RIGHT, false) && key(&mut panel, ESCAPE, false));
        assert!(!key(&mut panel, RIGHT, true));
    }

    #[test]
    fn without_a_controller_nothing_can_be_set() {
        let (mut panel, place) = panel();
        for state in [None, Some((volume(60, false), false))] {
            panel.answered(state);
            assert_eq!(
                (panel.sign(), panel.line()),
                (Sound::Unknown, "volume-none")
            );
            assert!(panel.slider(place).is_none() && panel.switch(place).is_none());
            panel.step(1);
            click(&mut panel, place, Point(place.0 + 50, place.1 + 64));
            assert_eq!(panel.next(), None);
        }
        for line in ["volume-none", "volume-off", "volume-now", "volume-outputs"] {
            assert_ne!(crate::i18n::text(line), line);
        }
    }
}

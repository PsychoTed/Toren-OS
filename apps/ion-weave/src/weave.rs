use crate::{game::*, ids::*};
use alloc::{vec, vec::Vec};
use core::time::Duration;
use toren_gui::app::*;

pub struct Weave {
    game: Game,
    best: u32,
    saved: Option<u32>,
    held: [bool; 4],
    help: bool,
    last: Duration,
    credit: u128,
    ticks: i64,
}
impl Default for Weave {
    fn default() -> Self {
        Self {
            game: Game::new(73),
            best: 0,
            saved: None,
            held: [false; 4],
            help: false,
            last: Duration::ZERO,
            credit: 0,
            ticks: 0,
        }
    }
}
#[derive(Clone)]
pub enum Msg {
    Tick(Duration),
    Hold(usize, bool),
    Aim(f32, bool),
    Launch,
    Pause,
    New,
    Slow,
    Help,
    Suspend,
    Data(bool),
}
impl Weave {
    fn load(&mut self, bytes: Option<&[u8]>) {
        let disk = match bytes {
            Some(raw) => core::str::from_utf8(raw)
                .ok()
                .and_then(|s| s.parse::<u32>().ok()),
            None => Some(0),
        };
        // Never replace an unreadable record with a possibly lower score.
        self.saved = disk;
        if let Some(value) = disk {
            self.best = self.best.max(value);
        }
    }
    fn pending_record(&self) -> Option<u32> {
        self.saved.filter(|&old| self.best > old).map(|_| self.best)
    }
    fn save(&mut self, write: impl FnOnce(&[u8]) -> bool) {
        use alloc::string::ToString;
        if let Some(score) = self.pending_record()
            && write(score.to_string().as_bytes())
        {
            self.saved = Some(score);
        }
    }
    /// Write a new record only at rest (GUI-125): after the data folder
    /// arrives, or when play stops (pause, help, focus loss, a lost orb,
    /// the end). Never per hit inside the tick path: each write is a
    /// file system commit.
    fn checkpoint(&self, loading: bool) -> bool {
        self.pending_record().is_some() && (loading || !self.running())
    }
    fn running(&self) -> bool {
        !self.help
            && !self.game.paused
            && (self.game.phase == Phase::Flight
                || self.game.phase == Phase::Ready && self.held.contains(&true))
    }
}
impl App for Weave {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::id(ION_WEAVE_TITLE)
    }
    fn window(&self) -> WindowSpec {
        WindowSpec::new(480, 440).uses_escape()
    }
    fn timers(&self) -> Vec<Timer<Msg>> {
        if self.running() {
            vec![stopwatch(
                "orbit",
                Duration::from_nanos(16_666_667),
                Msg::Tick,
            )]
        } else {
            Vec::new()
        }
    }
    fn key(&self, e: &KeyEvent) -> Option<Msg> {
        use Key::{Character, Named as K};
        Some(match e.key {
            K(Named::ArrowLeft) => Msg::Hold(0, e.pressed),
            Character('a') => Msg::Hold(1, e.pressed),
            K(Named::ArrowRight) => Msg::Hold(2, e.pressed),
            Character('d') => Msg::Hold(3, e.pressed),
            _ if !e.pressed => return None,
            Character(' ') => Msg::Launch,
            Character('p') | K(Named::Escape) => Msg::Pause,
            Character('n') => Msg::New,
            Character('s') => Msg::Slow,
            Character('h') => Msg::Help,
            _ => return None,
        })
    }
    fn key_release(&self, e: &KeyEvent) -> Option<Msg> {
        self.key(e)
    }
    fn activity(&self, a: Activity) -> Option<Msg> {
        (!a.focused || a.minimized).then_some(Msg::Suspend)
    }
    fn data_ready(&self, available: bool) -> Option<Msg> {
        Some(Msg::Data(available))
    }
    fn update(&mut self, m: Msg) -> Task {
        let g = &mut self.game;
        #[cfg(target_os = "none")]
        let loading = matches!(m, Msg::Data(true));
        match m {
            Msg::Suspend => {
                self.held.fill(false);
                // The launcher can report an unfocused window before the first serve.
                if g.phase == Phase::Flight {
                    g.paused = true;
                }
            }
            Msg::Data(available) => {
                self.saved = None;
                if available {
                    #[cfg(target_os = "none")]
                    if let Ok(bytes) = toren_app::data::read("best") {
                        self.load(bytes.as_deref());
                    }
                }
            }
            Msg::New => {
                let slow = g.slow;
                *g = Game::new(73);
                g.slow = slow;
                self.help = false;
                self.credit = 0;
                self.held.fill(false);
            }
            Msg::Help => {
                self.help = !self.help;
                self.held.fill(false);
            }
            Msg::Slow => g.slow = !g.slow,
            Msg::Pause => {
                if self.help {
                    self.help = false
                } else {
                    g.paused = !g.paused
                }
                self.held.fill(false);
            }
            _ if self.help || g.paused => {}
            Msg::Hold(i, on) => self.held[i] = on,
            Msg::Aim(x, launch) => {
                g.steer(x);
                if launch {
                    g.launch()
                }
            }
            Msg::Launch => g.launch(),
            Msg::Tick(now) => {
                // Keep fractional steps even across a pause. Late ticks carry elapsed time.
                self.credit += now.saturating_sub(self.last).as_nanos() * 120;
                if self.last.is_zero() {
                    self.ticks = 0;
                }
                self.ticks += 1;
                self.last = now;
                while self.credit >= 1_000_000_000 {
                    self.credit -= 1_000_000_000;
                    let [l, a, r, d] = self.held;
                    let input = ((r || d) as i8 - (l || a) as i8) as f32;
                    g.step(input, STEP);
                }
                self.best = self.best.max(g.score);
            }
        }
        #[cfg(target_os = "none")]
        if self.checkpoint(loading) {
            self.save(|bytes| toren_app::data::write("best", bytes).is_ok());
        }
        if !self.running() {
            self.last = Duration::ZERO;
        }
        Task::Unfocus
    }
    fn view(&self) -> Element<'_, Msg> {
        use Role::{Accent, Background, Ok, SurfaceRaised, TextBright, TextDim, Warning};
        let g = &self.game;
        let status = Text::id(STATUS)
            .with("s", i64::from(g.score))
            .with("l", i64::from(g.lives))
            .with("n", g.level as i64 + 1)
            .with("b", i64::from(self.best));
        let mut c = canvas(W, H)
            .fit(Fit::Contain)
            .name(self.title())
            .background(Background)
            .on_pointer(|p| match p.event {
                Pointer::Motion => Some(Msg::Aim(p.x, false)),
                Pointer::Press(Button::Primary) => Some(Msg::Aim(p.x, true)),
                _ => None,
            })
            .rounded_rect(6., 4., 468., 31., 9., SurfaceRaised)
            .text(
                0.,
                4.,
                W,
                31.,
                status.clone(),
                TextStyle::new(16., TextBright),
            )
            .region(region(1, 0., 4., W, 31., status));
        for i in 0..9 {
            c = c.fill_rect(
                8. + 58. * i as f32,
                65.,
                1.,
                330.,
                Paint::role(Accent).alpha(24),
            );
        }
        for (i, &hp) in g.cells.iter().enumerate() {
            if hp == 0 {
                continue;
            }
            let (x, y) = cell(i);
            let color = match hp {
                2 => Warning,
                STEEL => TextDim,
                _ => Accent,
            };
            c = c
                .rounded_rect(x, y, 54., 21., 5., Paint::role(color).alpha(65))
                .rounded_rect(x + 2., y + 2., 50., 3., 1., color);
            if hp == STEEL {
                for dx in [9., 45.] {
                    c = c.circle(x + dx, y + 12., 3., color);
                }
            } else {
                for j in 0..hp {
                    c = c.fill_rect(x + 13., y + 9. + 5. * f32::from(j), 28., 2., color);
                }
            }
        }
        let h = g.half();
        c = c
            .rounded_rect(g.bar - h, BAR, 2. * h, 10., 5., Ok)
            .rounded_rect(g.bar - h + 6., BAR + 2., 2. * h - 12., 3., 1., TextBright)
            .region(region(2, g.bar - h, BAR, 2. * h, 10., Text::id(PADDLE)))
            .circle(g.x, g.y, 13., Paint::role(Accent).alpha(50))
            .stroke_circle(g.x, g.y, 9., 1., Accent)
            .circle(g.x, g.y, R, TextBright)
            .region(region(
                3,
                g.x - R,
                g.y - R,
                2. * R,
                2. * R,
                Text::id(BALL).with("x", g.x as i64).with("y", g.y as i64),
            ));
        let line = |board: Canvas<Msg>, id, x, y, w, size, msg| {
            let text = Text::id(msg);
            board
                .text(x, y, w, 24., text.clone(), TextStyle::new(size, Role::Text))
                .region(region(id, x, y, w, 24., text))
        };
        c = line(c, 4, 0., 416., W, 13., HINT);
        for (i, (on, msg)) in [(g.slow, HALF), (g.span > 0., WIDE), (g.drag > 0., BRAKE)]
            .into_iter()
            .enumerate()
        {
            if on {
                c = line(c, 5 + i as u32, 160. * i as f32, 36., 160., 14., msg);
            }
        }
        if cfg!(feature = "test-trace") && self.running() {
            c = c.region(region(
                9,
                0.,
                0.,
                1.,
                1.,
                Text::id(TIMING)
                    .with("count", self.ticks)
                    .with("ms", self.last.as_millis() as i64),
            ));
        }
        let banner = if g.paused {
            Some(PAUSED)
        } else {
            match g.phase {
                Phase::Ready => Some(READY),
                Phase::Lost => Some(LOST),
                Phase::Won => Some(WON),
                Phase::Flight => None,
            }
        };
        if self.help {
            c = c.rounded_rect(12., 97., 456., 232., 14., SurfaceRaised);
            for (i, msg) in [ION_WEAVE_TITLE, MOVE_HELP, READY, KEYS, HALF, GUIDE]
                .into_iter()
                .enumerate()
            {
                let y = 112. + 34. * i as f32;
                c = c
                    .text(
                        0.,
                        y,
                        W,
                        28.,
                        Text::id(msg),
                        TextStyle::new(16., TextBright),
                    )
                    .region(region(20 + i as u32, 0., y, W, 28., Text::id(msg)));
            }
        } else if let Some(msg) = banner {
            c = c
                .rounded_rect(38., 284., 404., 46., 12., SurfaceRaised)
                .text(
                    38.,
                    284.,
                    404.,
                    46.,
                    Text::id(msg),
                    TextStyle::new(19., TextBright),
                )
                .region(region(10, 38., 284., 404., 46., Text::id(msg)));
        }
        c.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_tick_matches_regular_ticks() {
        let mut a = Weave::default();
        let mut b = Weave::default();
        for w in [&mut a, &mut b] {
            w.update(Msg::Launch);
            w.update(Msg::Hold(0, true));
            assert_eq!(w.timers().len(), 1);
        }
        for i in 1..=10 {
            a.update(Msg::Tick(Duration::from_millis(i * 20)));
        }
        b.update(Msg::Tick(Duration::from_millis(200)));
        assert_eq!(
            (a.game.x, a.game.y, a.game.bar),
            (b.game.x, b.game.y, b.game.bar)
        );
        assert!(a.game.bar < W / 2.);
        a.update(Msg::Pause);
        assert!(a.timers().is_empty());
        let y = a.game.y;
        a.update(Msg::Tick(Duration::from_secs(2)));
        assert_eq!(a.game.y, y);
        a.update(Msg::Pause);
        a.update(Msg::Tick(Duration::from_millis(17)));
        assert!(a.game.y < y);
        let _ = a.view();
    }

    #[test]
    fn record_survives_restart_and_late_data() {
        let mut w = Weave::default();
        w.load(Some(b"1200"));
        w.update(Msg::New);
        assert_eq!(w.best, 1200);
        assert_eq!(w.pending_record(), None);
        w.best = 1300;
        w.load(Some(b"1250"));
        assert_eq!(w.pending_record(), Some(1300));
        w.load(Some(b"bad"));
        assert_eq!(w.pending_record(), None);
        w.load(None);
        assert_eq!(w.pending_record(), Some(1300));
        let mut file = Vec::new();
        w.save(|_| false);
        assert_eq!(w.pending_record(), Some(1300));
        w.save(|bytes| {
            file.extend_from_slice(bytes);
            true
        });
        w.save(|_| panic!("unchanged score must not write"));
        let mut reopened = Weave::default();
        reopened.load(Some(&file));
        assert_eq!(reopened.best, 1300);
        w.update(Msg::Data(false));
        assert_eq!(w.pending_record(), None);
    }

    #[test]
    fn record_is_written_at_rest_not_per_hit() {
        let mut w = Weave::default();
        w.load(None);
        w.update(Msg::Launch);
        assert!(w.running());
        let mut writes = 0;
        for hit in 1..=10 {
            w.game.score = 50 * hit;
            w.update(Msg::Tick(Duration::from_millis(u64::from(hit) * 17)));
            if w.checkpoint(false) {
                w.save(|_| true);
                writes += 1;
            }
        }
        assert_eq!((writes, w.pending_record()), (0, Some(500)));
        w.update(Msg::Pause);
        assert!(w.checkpoint(false));
        w.save(|_| true);
        assert!(!w.checkpoint(false));
    }

    fn test_window() -> Ui<Weave> {
        let env = Environment {
            language: "en",
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        Ui::new(
            Weave::default(),
            env,
            toren_gui::Size {
                width: 480,
                height: 440,
            },
        )
        .unwrap()
    }

    #[test]
    fn resize_preserves_aspect_and_pointer_mapping() {
        let spec = Weave::default().window();
        assert!(spec.min.is_none() && spec.max.is_none());
        for scale in [100, 125, 150] {
            let mut ui = test_window();
            ui.set_scale(scale);
            // Logical window, fitted board and margins. Change shape in place.
            for (width, height, board_width, board_height) in [
                (960, 440, 480, 440),
                (240, 440, 240, 220),
                (960, 880, 960, 880),
                (480, 880, 480, 440),
            ] {
                ui.resize(toren_gui::Size {
                    width: width * scale as usize / 100,
                    height: height * scale as usize / 100,
                });
                let nodes = ui.semantics();
                let bounds = |prefix: &str| {
                    nodes
                        .iter()
                        .find(|node| node.name.starts_with(prefix))
                        .unwrap()
                        .bounds
                };
                let ball = bounds("Ball ");
                let paddle = bounds("Paddle");
                assert!(ball.width.abs_diff(ball.height) <= 1);
                // Semantic rectangles enclose fractional edges in whole pixels.
                let diameter = board_width / 40;
                assert!((diameter..=diameter + 1).contains(&(ball.width as usize)));
                let span = 84 * board_width / 480;
                assert!((span..=span + 1).contains(&(paddle.width as usize)));
                let left = (width - board_width) / 2;
                let top = (height - board_height) / 2;
                assert_eq!(paddle.y as usize, top + 405 * board_height / 440);
                let (x, y) = ui.to_buffer(
                    (left + board_width / 4) as i32,
                    (top + board_height / 2) as i32,
                );
                ui.pointer(x, y, Pointer::Motion);
                let pixel_center = 0.5 * W / (board_width * scale as usize / 100) as f32;
                assert!((ui.app().game.bar - 120. - pixel_center).abs() < 0.001);
                let (x, y) = ui.to_buffer(
                    (left + board_width / 2) as i32,
                    (top + board_height / 2) as i32,
                );
                ui.pointer(x, y, Pointer::Motion);
                assert!((ui.app().game.bar - 240. - pixel_center).abs() < 0.001);
            }
        }
    }

    #[test]
    fn scaled_hover_click_and_held_arrow() {
        for scale in [100, 125, 150] {
            let mut ui = test_window();
            ui.set_scale(scale);
            ui.resize(toren_gui::Size {
                width: 480 * scale as usize / 100,
                height: 440 * scale as usize / 100,
            });
            ui.tick(Duration::ZERO);
            ui.set_activity(false, false);
            ui.set_activity(true, false);
            assert!(!ui.app().game.paused);
            let (x, y) = ui.to_buffer(160, 280);
            ui.pointer(x, y, Pointer::Motion);
            assert!((ui.app().game.bar - 160.).abs() < 1.);
            ui.pointer(x, y, Pointer::Press(Button::Primary));
            ui.pointer(x, y, Pointer::Release(Button::Primary));
            assert_eq!(ui.app().game.phase, Phase::Flight);
            ui.key(scancode::ARROW_LEFT, true);
            ui.tick(Duration::from_millis(100));
            let bar = ui.app().game.bar;
            assert!(bar < 159.);
            ui.key(scancode::ARROW_LEFT, false);
            ui.tick(Duration::from_millis(200));
            assert_eq!(bar, ui.app().game.bar);
            ui.key(scancode::ARROW_LEFT, true);
            ui.set_activity(false, false);
            assert!(ui.app().game.paused);
            assert_eq!(ui.app().held, [false; 4]);
            assert!(ui.next_timer().is_none());
            ui.set_activity(false, true);
            ui.set_activity(true, false);
            assert!(ui.app().game.paused);
            ui.key(scancode::ESCAPE, true);
            assert!(!ui.app().game.paused);
            ui.set_activity(false, true);
            assert!(ui.app().game.paused);
            assert!(ui.next_timer().is_none());
        }
    }
}

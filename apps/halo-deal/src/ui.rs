use crate::{
    game::*,
    ids::{
        ACTIONS, AUTO, BACK, COLUMN, COLUMN_0, COLUMN_1, COLUMN_2, COLUMN_3, FACE_0, FACE_1,
        FACE_2, FACE_3, GOAL, HALO_DEAL_TITLE, HELP, HIDDEN, HOME as HOME_ID, JUMP, KEYS, MODE,
        MORE, NEW, RANK, RESTART, RULES, SEND, STATS, STOCK as STOCK_ID, UNDO, WASTE as WASTE_ID,
        WON,
    },
};
use Role::{Accent, Ok, Surface, SurfaceRaised, TextBright, TextDim, Warning};
use alloc::string::ToString;
use alloc::{vec, vec::Vec};
use core::time::Duration;
use toren_gui::app::*;

type Spot = (usize, usize);
const PILE: usize = 31;
fn encode((p, i): Spot) -> u32 {
    (32 * p + i + 1) as u32
}
fn decode(id: u32) -> Spot {
    let v = id as usize - 1;
    (v / 32, v % 32)
}

#[derive(Clone, Copy)]
pub enum Msg {
    Focus(u32),
    Pointer(CanvasPointer),
    Menu(u32),
    Key(char),
    Tick,
    Step,
}
struct Drag {
    from: Spot,
    start: (f32, f32),
    at: (f32, f32),
    dragged: bool,
}
pub struct Table {
    game: Game,
    focus: u32,
    held: Option<Spot>,
    drag: Option<Drag>,
    menu: bool,
    help: bool,
    auto: bool,
    seconds: i64,
}
#[cfg(target_os = "none")]
fn fresh_seed() -> u64 {
    let mut bytes = [0u8; 8];
    if libtoren::random_fill(&mut bytes).is_ok() {
        return u64::from_le_bytes(bytes);
    }
    libtoren::clock_get().expect("monotonic clock")
}
#[cfg(test)]
fn fresh_seed() -> u64 {
    use core::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(100);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
impl Default for Table {
    fn default() -> Self {
        Self::new(
            if cfg!(feature = "test-trace") {
                20
            } else {
                fresh_seed()
            },
            1,
        )
    }
}
impl Table {
    fn new(seed: u64, draw: usize) -> Self {
        Self {
            game: Game::new(seed, draw),
            focus: encode((STOCK, PILE)),
            held: None,
            drag: None,
            menu: false,
            help: false,
            auto: false,
            seconds: 0,
        }
    }
    fn spot(&self, id: u32) -> Spot {
        let (p, i) = decode(id);
        (p, i.min(self.game.board.piles[p].len().saturating_sub(1)))
    }
    fn pick(&mut self, id: u32) {
        let (p, i) = self.spot(id);
        if let Some((a, b)) = self.held.take() {
            self.game.play(a, b, p);
        } else if p == STOCK {
            self.game.deal();
        } else if self.game.pick(p, i) {
            self.held = Some((p, i))
        }
    }
    fn pointer(&mut self, e: CanvasPointer) {
        let at = (e.x, e.y);
        match e.event {
            Pointer::Press(Button::Primary) => {
                self.auto = false;
                self.drag = e.origin.map(|id| Drag {
                    from: self.spot(id),
                    start: at,
                    dragged: false,
                    at,
                });
            }
            Pointer::Motion => {
                if let Some(d) = &mut self.drag {
                    d.at = at;
                    d.dragged = e.dragged;
                }
            }
            Pointer::Release(Button::Primary) => {
                if self.drag.take().is_none() {
                    return;
                }
                let (Some(origin), Some(id)) = (e.origin, e.region) else {
                    return;
                };
                let (p, i) = self.spot(origin);
                if e.dragged {
                    self.held = None;
                    self.game.play(p, i, decode(id).0);
                } else if origin == id {
                    if self.held.is_some() || p == STOCK {
                        self.pick(id)
                    } else {
                        self.game.send(p, i);
                    }
                }
            }
            Pointer::Cancel => self.drag = None,
            _ => (),
        }
    }
    fn action(&mut self, k: char) {
        self.drag = None;
        self.auto = false;
        self.menu = false;
        if k == 'h' {
            self.help = !self.help;
            return;
        }
        self.help = false;
        let g = &self.game;
        match k {
            'n' => *self = Self::new(fresh_seed(), g.draw),
            'r' => *self = Self::new(g.seed, g.draw),
            'm' => *self = Self::new(g.seed, 4 - g.draw),
            'u' => self.game.undo(),
            'd' => {
                self.game.deal();
            }
            'a' => self.auto = true,
            'f' => {
                let (p, i) = self.held.unwrap_or_else(|| self.spot(self.focus));
                self.game.send(p, i);
            }
            'p' => {
                self.pick(self.focus);
                return;
            }
            _ => (),
        }
        self.held = None
    }
}
fn control<'a>(id: MsgId, k: char) -> Element<'a, Msg> {
    button(Text::id(id)).on_press(Msg::Key(k)).fill()
}
impl App for Table {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::id(HALO_DEAL_TITLE)
    }
    fn window(&self) -> WindowSpec {
        WindowSpec::new(780, 570).min(540, 410)
    }
    fn timers(&self) -> Vec<Timer<Msg>> {
        let mut timers = vec![];
        if !self.game.won() {
            timers.push(every("time", Duration::from_secs(1), Msg::Tick))
        }
        if self.auto {
            timers.push(every("finish", Duration::from_millis(240), Msg::Step))
        }
        timers
    }
    fn key(&self, e: &KeyEvent) -> Option<Msg> {
        if !e.pressed {
            return None;
        }
        match e.key {
            Key::Named(Named::Enter) | Key::Character(' ') => Some(Msg::Key('p')),
            Key::Named(Named::Escape) => Some(Msg::Key('x')),
            Key::Character(c) if "dnrumhafp1234567wijkl".contains(c.to_ascii_lowercase()) => {
                Some(Msg::Key(c.to_ascii_lowercase()))
            }
            _ => None,
        }
    }
    fn update(&mut self, m: Msg) -> Task {
        match m {
            Msg::Tick => self.seconds += 1,
            Msg::Step => {
                if self.auto {
                    self.auto = self.game.step()
                }
            }
            Msg::Focus(id) => self.focus = id,
            Msg::Menu(id) => {
                self.action('x');
                self.focus = id;
                self.menu = true;
                return Task::Focus("send");
            }
            Msg::Key(k) if "1234567wijkl".contains(k) && !self.help => {
                let (p, i) = self.spot(self.focus);
                let target = match k {
                    'w' => WASTE,
                    'j' | 'k' => p,
                    'i' => STOCK,
                    'l' => {
                        if (HOME..HOME + 3).contains(&p) {
                            p + 1
                        } else {
                            HOME
                        }
                    }
                    _ => k as usize - '1' as usize,
                };
                let len = self.game.board.piles[target].len();
                let index = match k {
                    _ if len == 0 => PILE,
                    'j' => i.saturating_sub(1),
                    'k' => (i + 1).min(len - 1),
                    _ => len - 1,
                };
                self.menu = false;
                self.auto = false;
                self.focus = encode((target, index));
                return Task::FocusRegion("table", self.focus);
            }
            Msg::Key(k) => {
                let restore = self.menu || self.help;
                self.action(k);
                if restore && !self.help {
                    return Task::FocusRegion("table", self.focus);
                }
            }
            Msg::Pointer(e) => {
                if self.menu && matches!(e.event, Pointer::Press(Button::Primary)) {
                    self.menu = false;
                } else {
                    self.pointer(e);
                }
            }
        }
        Task::None
    }
    fn view(&self) -> Element<'_, Msg> {
        if self.help {
            return column(vec![
                label(self.title()).size(TextSize::Title),
                label(Text::id(GOAL)),
                label(Text::id(RULES)),
                label(Text::id(KEYS)),
                label(Text::id(JUMP)),
                label(Text::id(ACTIONS)),
                label(Text::id(MORE)),
                control(BACK, 'x'),
            ])
            .padding(12)
            .spacing(10);
        }
        let stats = Text::id(STATS)
            .with("moves", self.game.moves)
            .with("s", self.seconds);
        let bar = if self.menu {
            row(vec![
                control(SEND, 'f').id("send"),
                control(UNDO, 'u'),
                control(NEW, 'n'),
                control(BACK, 'x'),
            ])
        } else {
            row(vec![
                control(NEW, 'n'),
                control(RESTART, 'r'),
                button(Text::id(MODE).with("n", self.game.draw as i64))
                    .on_press(Msg::Key('m'))
                    .fill(),
                control(UNDO, 'u'),
                control(AUTO, 'a'),
                control(HELP, 'h'),
            ])
        };
        column(vec![
            bar.spacing(4),
            self.board().id("table").fill(),
            row(vec![
                label(stats).status(),
                label(if self.game.won() {
                    Text::id(WON)
                } else {
                    self.title()
                })
                .color(Accent),
            ])
            .spacing(20),
        ])
        .padding(6)
        .spacing(4)
    }
}
const W: f32 = 88.;
const H: f32 = 110.;
fn glyph(mut b: Canvas<Msg>, s: usize, x: f32, y: f32, r: f32) -> Canvas<Msg> {
    let ink = if s.is_multiple_of(2) {
        TextBright
    } else {
        Warning
    };
    let sign = if s == 1 { -1. } else { 1. };
    if s == 3 {
        return b.fill_path(
            path()
                .move_to(x, y - r)
                .line_to(x + r * 0.75, y)
                .line_to(x, y + r)
                .line_to(x - r * 0.75, y)
                .close(),
            ink,
        );
    }
    if s != 1 {
        b = b.line(x, y, x, y + r, r * 0.3, ink).line(
            x - r * 0.36,
            y + r,
            x + r * 0.36,
            y + r,
            r * 0.2,
            ink,
        )
    }
    for side in [-1., 1.] {
        b = b.circle(x + side * r * 0.42, y + sign * r * 0.15, r * 0.48, ink)
    }
    if s == 2 {
        b.circle(x, y - r * 0.55, r * 0.5, ink)
    } else {
        b.fill_path(
            path()
                .move_to(x - r * 0.82, y - sign * r * 0.1)
                .line_to(x, y - sign * r)
                .line_to(x + r * 0.82, y - sign * r * 0.1)
                .close(),
            ink,
        )
    }
}
fn ranked(id: MsgId, c: Card) -> Text {
    let key = match c.rank() {
        1 => "ace",
        11 => "jack",
        12 => "queen",
        13 => "king",
        _ => "number",
    };
    Text::id(id)
        .with("rank", key.to_string())
        .with("number", c.rank() as i64)
}
fn card(mut b: Canvas<Msg>, x: f32, y: f32, c: Card, down: bool, selected: bool) -> Canvas<Msg> {
    let edge = if selected {
        Ok
    } else if down {
        Accent
    } else {
        TextDim
    };
    b = b.rounded_rect(x, y, W, H, 7., edge).rounded_rect(
        x + 2.,
        y + 2.,
        W - 4.,
        H - 4.,
        6.,
        SurfaceRaised,
    );
    if down {
        for r in [9., 19., 29.] {
            b = b.stroke_circle(x + 44., y + 55., r, 1.5, Accent)
        }
        return b.line(x + 10., y + 10., x + 78., y + 10., 2., Accent).line(
            x + 20.,
            y + 79.,
            x + 68.,
            y + 31.,
            2.,
            Accent,
        );
    }
    let s = c.suit();
    b = b.text(
        x + 6.,
        y + 1.,
        32.,
        21.,
        ranked(RANK, c),
        TextStyle::new(17., TextBright),
    );
    b = glyph(b, s, x + 70., y + 11., 7.);
    b = b.stroke_circle(x + 44., y + 62., 28., 1.5, Paint::role(Accent).alpha(135));
    glyph(b, s, x + 44., y + 62., 17.)
}
impl Table {
    fn board(&self) -> Element<'_, Msg> {
        let mut b = canvas(700., 458.)
            .name(self.title())
            .background(Surface)
            .on_focus(Msg::Focus)
            .on_pointer(|e| Some(Msg::Pointer(e)));
        let board = &self.game.board;
        let mut floating = None;
        for (p, cards) in board.piles.iter().enumerate() {
            let slot = match p {
                STOCK => 0,
                WASTE => 1,
                HOME.. => p - HOME + 3,
                _ => p,
            };
            let x = slot as f32 * 100. + 6.;
            let y = if p < 7 { 130. } else { 6. };
            let name = match p {
                STOCK => Text::id(STOCK_ID),
                WASTE => Text::id(WASTE_ID),
                HOME.. => Text::id(HOME_ID),
                _ => cards.last().map_or_else(
                    || Text::id(COLUMN),
                    |&c| ranked([COLUMN_0, COLUMN_1, COLUMN_2, COLUMN_3][c.suit()], c),
                ),
            }
            .with("n", cards.len() as i64)
            .with("p", (if p >= HOME { p - HOME } else { p } + 1) as i64);
            let id = encode((p, PILE));
            b = b
                .stroke_rect(x, y, W, H, 1., TextDim)
                .region(region(id, x, y, W, H, name.clone()).on_secondary_press(Msg::Menu(id)));
            if p >= HOME {
                b = glyph(b, p - HOME, x + 44., y + 54., 12.)
            }
            if p == STOCK || p == WASTE {
                b = b.text(
                    x,
                    y + 40.,
                    W,
                    22.,
                    name,
                    TextStyle::new(13., Role::Text).align(Align::Center),
                )
            }
            let buried = if p < 7 { board.hidden[p] } else { 0 };
            let stride = ((210. - buried as f32 * 11.)
                / cards.len().saturating_sub(buried + 1).max(1) as f32)
                .min(26.);
            for (i, &c) in cards.iter().enumerate() {
                let cy = y + if p < 7 {
                    11. * i.min(buried) as f32 + stride * i.saturating_sub(buried) as f32
                } else {
                    0.
                };
                let down = p == STOCK || i < buried;
                let name = if down {
                    Text::id(HIDDEN)
                } else {
                    ranked([FACE_0, FACE_1, FACE_2, FACE_3][c.suit()], c)
                };
                let id = encode((p, i));
                let sel = self.held.is_some_and(|(a, j)| p == a && i >= j);
                let top = i + 1 == cards.len();
                let height = if top || p >= 7 {
                    H
                } else if down {
                    11.
                } else {
                    stride
                };
                b = b.region(
                    region(id, x, cy, W, height, name)
                        .selected(sel)
                        .on_secondary_press(Msg::Menu(id)),
                );
                if p >= 7 && !top {
                    continue;
                }
                if let Some(d) = self.drag.as_ref().filter(|d| {
                    d.dragged && d.from.0 == p && self.game.pick(p, d.from.1) && i >= d.from.1
                }) {
                    if i == d.from.1 {
                        floating =
                            Some((x + d.at.0 - d.start.0, cy + d.at.1 - d.start.1, &cards[i..]))
                    }
                    continue;
                }
                b = card(b, x, cy, c, down, sel);
            }
        }
        if let Some((x, y, cards)) = floating {
            for (i, &c) in cards.iter().enumerate() {
                b = card(b, x, y + i as f32 * 22., c, false, true)
            }
        }
        b.into()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use toren_gui::Size;
    fn test_ui() -> Ui<Table> {
        Ui::new(
            Table::new(20, 1),
            Environment {
                language: "en",
                translations: &crate::TRANSLATIONS,
                keyboard: Layout::Us,
                palette: Palette::NIGHT,
                fonts: Vec::new(),
            },
            Size {
                width: 780,
                height: 570,
            },
        )
        .unwrap()
    }
    fn drag_ace(ui: &mut Ui<Table>) -> (i32, i32) {
        let (x, y) = ui
            .semantics()
            .into_iter()
            .filter(|n| n.role == SemanticRole::Cell)
            .nth(4)
            .unwrap()
            .bounds
            .center();
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x + 100, y, Pointer::Motion);
        assert!(ui.app().drag.is_some());
        (x, y)
    }
    #[test]
    fn new_deals_and_restart_replays() {
        let mut table = Table::default();
        let seed = table.game.seed;
        table.action('n');
        assert_ne!(table.game.seed, seed);
        let board = table.game.board.clone();
        table.action('d');
        table.action('r');
        assert_eq!(table.game.board, board);
        assert_eq!(table.game.moves, 0);
    }
    #[test]
    fn translated_ace_and_tableau() {
        let mut ui = test_ui();
        for (locale, name) in [
            ("en", "ace of spades"),
            ("sv", "spader ess"),
            ("de", "Pik Ass"),
            ("fr", "as de pique"),
        ] {
            ui.set_language(locale).unwrap();
            assert_eq!(
                ui.semantics()
                    .iter()
                    .filter(|n| n.name.contains(name))
                    .count(),
                2,
                "{locale}"
            );
        }
    }
    #[test]
    fn drag_back_is_not_a_click() {
        let mut ui = test_ui();
        let (x, y) = drag_ace(&mut ui);
        ui.pointer(x, y, Pointer::Motion);
        ui.pointer(x, y, Pointer::Release(Button::Primary));
        assert!(ui.app().game.history.is_empty());
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x, y, Pointer::Release(Button::Primary));
        assert_eq!(ui.app().game.board.piles[HOME].len(), 1);
    }
    #[test]
    fn cancel_clears_drag() {
        let mut ui = test_ui();
        let (x, y) = drag_ace(&mut ui);
        ui.pointer(x, y, Pointer::Cancel);
        assert!(ui.app().drag.is_none());
        drag_ace(&mut ui);
        ui.key(1, true);
        ui.key(1, false);
        ui.pointer(x + 20, y, Pointer::Motion);
        assert!(ui.app().drag.is_none());
        assert!(ui.app().game.history.is_empty());
    }
    #[test]
    fn scaled_drag_and_keyboard() {
        for scale in [100, 125, 150] {
            let size = Size {
                width: 780 * scale / 100,
                height: 570 * scale / 100,
            };
            let mut ui = Ui::new(
                Table::new(20, 1),
                Environment {
                    language: "en",
                    translations: &crate::TRANSLATIONS,
                    keyboard: Layout::Us,
                    palette: Palette::NIGHT,
                    fonts: Vec::new(),
                },
                size,
            )
            .unwrap();
            ui.set_scale(scale as u32);
            ui.tick(Duration::ZERO);
            let mut pixels = vec![[0; 4]; size.width * size.height];
            ui.paint(&mut pixels);
            let regions: Vec<_> = ui
                .semantics()
                .into_iter()
                .filter(|n| n.role == SemanticRole::Cell)
                .collect();
            assert_eq!(regions.len(), 65);
            let at = |n: usize| {
                let (x, y) = regions[n].bounds.center();
                ui.to_buffer(x, y)
            };
            // Six pile nodes plus the 21 cards in the first six columns.
            let (x, y) = at(26);
            let (a, b) = at(34);
            ui.pointer(x, y, Pointer::Press(Button::Primary));
            ui.pointer(-10, -10, Pointer::Motion);
            ui.pointer(-10, -10, Pointer::Release(Button::Primary));
            assert!(ui.app().drag.is_none());
            assert!(ui.app().game.history.is_empty());
            ui.pointer(x, y, Pointer::Press(Button::Primary));
            ui.pointer(a, b, Pointer::Motion);
            ui.pointer(a, b, Pointer::Release(Button::Primary));
            assert_eq!(ui.app().game.history.len(), 1);
            ui.key(0x1c, true);
            ui.key(0x1c, false);
            assert!(ui.app().held.is_some(), "focus {:?}", ui.focused_region());
            ui.key(1, true);
            ui.key(1, false);
            ui.key(0x20, true);
            ui.key(0x20, false);
            assert_eq!(ui.app().game.history.len(), 2);
            ui.key(0x16, true);
            ui.key(0x16, false);
            assert_eq!(ui.app().game.history.len(), 1);
            ui.pointer(a, b, Pointer::Press(Button::Secondary));
            ui.pointer(a, b, Pointer::Release(Button::Secondary));
            assert!(ui.app().menu);
            ui.key(1, true);
            ui.key(1, false);
            assert!(!ui.app().menu);
            for code in [0x02, 0x1c, 0x07, 0x1c] {
                ui.key(code, true);
                ui.key(code, false);
            }
            assert!(ui.app().game.board.piles[0].is_empty());
            assert_eq!(ui.app().game.history.len(), 2);
        }
    }
    #[test]
    fn a_drag_in_full_screen_repaints_only_around_the_card() {
        let size = Size {
            width: 3840,
            height: 2160,
        };
        let environment = Environment {
            language: "en",
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let mut ui = Ui::new(Table::new(20, 1), environment, size).unwrap();
        ui.tick(Duration::ZERO);
        let mut frame = vec![[0; 4]; size.width * size.height];
        ui.paint(&mut frame);
        let card = ui
            .semantics()
            .into_iter()
            .filter(|n| n.role == SemanticRole::Cell)
            .nth(26)
            .unwrap();
        let (x, y) = card.bounds.center();
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x + 40, y, Pointer::Motion);
        ui.repaint(&mut frame);
        ui.pointer(x + 60, y + 10, Pointer::Motion);
        let changed = ui.repaint(&mut frame).unwrap();
        let area = u64::from(changed.width) * u64::from(changed.height);
        assert!(area * 10 < 3840 * 2160, "{changed:?}");
    }
}

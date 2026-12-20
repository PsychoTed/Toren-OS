// SPDX-License-Identifier: MIT OR Apache-2.0

//! Auto-hide of the desktop components (`desktop.autohide`, issue #491).
//!
//! Pure state, without drawing. With `maximized`, the components hide
//! while the top window is maximized, and a maximized window fills the
//! output. A pointer resting on the top or bottom row of the output brings
//! back the components of that edge as an overlay: the window under them
//! keeps its size and its keyboard focus. They hide again once the pointer
//! leaves the band they occupy. An open Apps menu keeps its button's edge
//! shown, so Super still opens the menu with its button in view.
//!
//! Only the untrusted-looking desktop components hide. Trusted surfaces
//! (secure attention view, unlock, full-screen indicator) never consult
//! this module.
#![forbid(unsafe_code)]

use crate::{components::Output, placement::Point, rect::Rect};
use toren_settings::AutoHide as Mode;

/// How long the pointer rests on an edge row before the components come
/// back: long enough that a quick move to a maximized window's title bar
/// (its close button sits in the top-right corner, where the clock is)
/// does not reveal them.
pub const REVEAL_DELAY_NS: u64 = 300_000_000;
/// Rows past a revealed component that still count as inside its band.
const SLACK: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

impl Edge {
    pub const ALL: [Self; 2] = [Self::Top, Self::Bottom];

    /// The edge a component belongs to: the one nearer its centre. A
    /// component moved to a side of the output goes with the nearer of
    /// the top and bottom edges.
    pub fn of(rect: Rect, output: Output) -> Self {
        let centre = u64::from(rect.1) * 2 + u64::from(rect.3);
        if centre < u64::from(output.height) {
            Self::Top
        } else {
            Self::Bottom
        }
    }

    const fn bit(self) -> u8 {
        match self {
            Self::Top => 1,
            Self::Bottom => 2,
        }
    }
}

/// The band of the output an edge's components occupy, from the edge to
/// the far side of the farthest of them, full width. `rows` is the
/// minimum depth (the component row the work area keeps free).
pub fn band(edge: Edge, rects: &[Rect], output: Output, rows: u32) -> Rect {
    let height = output.height;
    let on_edge = rects
        .iter()
        .filter(|rect| rect.2 != 0 && rect.3 != 0 && Edge::of(**rect, output) == edge);
    let depth = match edge {
        Edge::Top => on_edge.map(|r| r.1.saturating_add(r.3)).max(),
        Edge::Bottom => on_edge.map(|r| height.saturating_sub(r.1)).max(),
    }
    .map_or(rows, |depth| depth.saturating_add(SLACK).max(rows))
    .min(height);
    match edge {
        Edge::Top => Rect(0, 0, output.width, depth),
        Edge::Bottom => Rect(0, height - depth, output.width, depth),
    }
}

fn inside(rect: Rect, Point(x, y): Point) -> bool {
    rect.intersect(Rect(x, y, 1, 1)).is_some()
}

#[derive(Clone, Copy, Debug)]
pub struct AutoHide {
    pub mode: Mode,
    /// Edges the pointer revealed.
    revealed: u8,
    /// The pointer rests on this edge's row since the given time.
    pending: Option<(Edge, u64)>,
}

impl AutoHide {
    pub const fn new(mode: Mode) -> Self {
        Self {
            mode,
            revealed: 0,
            pending: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.mode == Mode::Maximized
    }

    /// Which edges hide now: a bit per [`Edge`]. `maximized` says whether
    /// the top window is maximized; `kept` holds edges that must stay
    /// (the Apps menu is open, a component is being dragged).
    pub fn hidden(&self, maximized: bool, kept: u8) -> u8 {
        if !self.enabled() || !maximized {
            return 0;
        }
        (Edge::Top.bit() | Edge::Bottom.bit()) & !(self.revealed | kept)
    }

    pub fn mask(edge: Edge) -> u8 {
        edge.bit()
    }

    /// The pointer moved to `cursor`. `bands` are the areas of the top and
    /// bottom components, from [`band`].
    pub fn pointer(&mut self, cursor: Point, output: Output, bands: [Rect; 2], now: u64) {
        if !self.enabled() {
            *self = Self::new(self.mode);
            return;
        }
        for (edge, band) in Edge::ALL.into_iter().zip(bands) {
            if self.revealed & edge.bit() != 0 && !inside(band, cursor) {
                self.revealed &= !edge.bit();
            }
        }
        let at = if cursor.1 == 0 {
            Some(Edge::Top)
        } else if cursor.1 + 1 >= output.height {
            Some(Edge::Bottom)
        } else {
            None
        };
        self.pending = match (at, self.pending) {
            (Some(edge), _) if self.revealed & edge.bit() != 0 => None,
            (Some(edge), Some((pending, since))) if pending == edge => Some((edge, since)),
            (Some(edge), _) => Some((edge, now)),
            (None, _) => None,
        };
    }

    /// Reveal the pending edge once the pointer has rested long enough.
    /// Returns true when an edge was revealed.
    pub fn tick(&mut self, now: u64) -> bool {
        match self.pending {
            Some((edge, since)) if now.saturating_sub(since) >= REVEAL_DELAY_NS => {
                self.pending = None;
                self.revealed |= edge.bit();
                true
            }
            _ => false,
        }
    }

    /// When [`AutoHide::tick`] must run next.
    pub fn deadline(&self) -> Option<u64> {
        self.pending
            .map(|(_, since)| since.saturating_add(REVEAL_DELAY_NS).min(u64::MAX - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Output = Output {
        width: 1024,
        height: 768,
    };
    /// The default row: Apps button, usage, tray and clock at the top, the
    /// dock at the bottom.
    const RECTS: [Rect; 5] = [
        Rect(8, 8, 40, 24),
        Rect(600, 8, 114, 24),
        Rect(722, 8, 96, 24),
        Rect(824, 8, 192, 24),
        Rect(476, 736, 72, 24),
    ];
    const MS: u64 = 1_000_000;

    fn bands() -> [Rect; 2] {
        Edge::ALL.map(|edge| band(edge, &RECTS, OUTPUT, 40))
    }

    #[test]
    fn off_never_hides_and_maximized_hides_only_over_a_maximized_window() {
        let off = AutoHide::new(Mode::Off);
        assert_eq!(off.hidden(true, 0), 0);
        let on = AutoHide::new(Mode::Maximized);
        assert_eq!(on.hidden(false, 0), 0);
        assert_eq!(on.hidden(true, 0), 3);
        // An open Apps menu keeps its button's edge.
        assert_eq!(on.hidden(true, AutoHide::mask(Edge::Top)), 2);
    }

    #[test]
    fn components_belong_to_the_nearer_edge() {
        assert_eq!(Edge::of(RECTS[0], OUTPUT), Edge::Top);
        assert_eq!(Edge::of(RECTS[4], OUTPUT), Edge::Bottom);
        // Moved to the left side, just above or below the middle.
        assert_eq!(Edge::of(Rect(0, 371, 40, 24), OUTPUT), Edge::Top);
        assert_eq!(Edge::of(Rect(0, 372, 40, 24), OUTPUT), Edge::Bottom);
    }

    #[test]
    fn bands_reach_from_the_edge_past_the_farthest_component() {
        assert_eq!(bands(), [Rect(0, 0, 1024, 40), Rect(0, 728, 1024, 40)]);
        // A clock floated lower on the top half deepens the top band.
        let mut rects = RECTS;
        rects[3] = Rect(824, 200, 192, 24);
        assert_eq!(band(Edge::Top, &rects, OUTPUT, 40), Rect(0, 0, 1024, 232));
        // No component on an edge: the default row still counts.
        assert_eq!(
            band(Edge::Bottom, &RECTS[..4], OUTPUT, 40),
            Rect(0, 728, 1024, 40)
        );
    }

    #[test]
    fn resting_on_an_edge_reveals_it_after_the_delay_until_the_pointer_leaves() {
        let mut state = AutoHide::new(Mode::Maximized);
        state.pointer(Point(900, 0), OUTPUT, bands(), 10 * MS);
        assert_eq!(state.deadline(), Some(10 * MS + REVEAL_DELAY_NS));
        // Moving along the edge keeps the start time.
        state.pointer(Point(950, 0), OUTPUT, bands(), 100 * MS);
        assert!(!state.tick(10 * MS + REVEAL_DELAY_NS - 1));
        assert_eq!(state.hidden(true, 0), 3);
        assert!(state.tick(10 * MS + REVEAL_DELAY_NS));
        assert_eq!(state.hidden(true, 0), AutoHide::mask(Edge::Bottom));
        assert_eq!(state.deadline(), None);
        // Inside the band it stays; below it, it hides again.
        state.pointer(Point(950, 39), OUTPUT, bands(), 400 * MS);
        assert_eq!(state.hidden(true, 0), 2);
        state.pointer(Point(950, 40), OUTPUT, bands(), 410 * MS);
        assert_eq!(state.hidden(true, 0), 3);
    }

    #[test]
    fn a_quick_pass_over_the_edge_reveals_nothing() {
        let mut state = AutoHide::new(Mode::Maximized);
        state.pointer(Point(1020, 0), OUTPUT, bands(), 0);
        state.pointer(Point(1020, 6), OUTPUT, bands(), 50 * MS);
        assert!(!state.tick(REVEAL_DELAY_NS * 2));
        assert_eq!(state.deadline(), None);
        assert_eq!(state.hidden(true, 0), 3);
    }

    #[test]
    fn the_bottom_edge_reveals_the_dock() {
        let mut state = AutoHide::new(Mode::Maximized);
        state.pointer(Point(500, 767), OUTPUT, bands(), 0);
        assert!(state.tick(REVEAL_DELAY_NS));
        assert_eq!(state.hidden(true, 0), AutoHide::mask(Edge::Top));
        state.pointer(Point(500, 700), OUTPUT, bands(), REVEAL_DELAY_NS + 1);
        assert_eq!(state.hidden(true, 0), 3);
    }

    #[test]
    fn turning_it_off_forgets_reveals() {
        let mut state = AutoHide::new(Mode::Maximized);
        state.pointer(Point(500, 0), OUTPUT, bands(), 0);
        assert!(state.tick(REVEAL_DELAY_NS));
        state.mode = Mode::Off;
        state.pointer(Point(500, 0), OUTPUT, bands(), REVEAL_DELAY_NS);
        assert_eq!(state.deadline(), None);
        state.mode = Mode::Maximized;
        assert_eq!(state.hidden(true, 0), 3);
    }
}

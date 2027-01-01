// SPDX-License-Identifier: MIT OR Apache-2.0
//! The small menu at the pointer after a click with the right button on an entry of the dock: start the program once more, have it in
//! the dock or not, and close what it has open. No system calls and no drawing: those are in `main`.
//!
//! As the volume panel, the compositor draws it above every window, and it keeps the keys typed while it is open.
#![forbid(unsafe_code)]

use crate::components::{Output, TRUST_MARGIN};
use crate::installed::AppId;
use crate::launcher::{PIN, ROW_HEIGHT, UNPIN};
use crate::{placement::Point, rect::Rect, sak::KeyEvent};

const WIDTH: u32 = 224;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;
const UP: u16 = 0x148;
const DOWN: u16 = 0x150;
const MOST_ROWS: usize = 3;

/// What was clicked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct About {
    /// The program. Empty for a window of one that the menu does not have.
    pub id: AppId,
    /// Its window, the one in front if there are several.
    pub window: Option<usize>,
    /// The entry is for all windows of the program.
    pub several: bool,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Row {
    /// The program's own name: start it.
    Program,
    /// A message ID.
    Text(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Start(AppId),
    /// It is in the dock from now on, or not any more.
    Pin(AppId, bool),
    /// Close this window, or with `true` all that are of the same program.
    Close(usize, bool),
}

#[derive(Default)]
pub struct Popup {
    open: Option<(Point, About)>,
    /// The row that Enter takes.
    selected: Option<usize>,
    /// The left button went down on this row, or beside the menu.
    pressed: Option<Option<usize>>,
    changed: bool,
    /// Keys that went down here: they come up here too, also when the menu is closed by then.
    captured: [u64; 8],
}

impl About {
    fn rows(&self) -> impl Iterator<Item = (Row, Answer)> + use<> {
        let Self {
            id,
            window,
            several,
            pinned,
        } = *self;
        let pin = if pinned { UNPIN } else { PIN };
        let program = [
            (Row::Program, Answer::Start(id)),
            (Row::Text(pin), Answer::Pin(id, !pinned)),
        ];
        let program = program.into_iter().filter(move |_| id != AppId::EMPTY);
        let close = match several {
            true => "dock-close-all",
            false => "dock-close",
        };
        let close = move |slot| (Row::Text(close), Answer::Close(slot, several));
        program.chain(window.map(close))
    }
}

impl Popup {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn about(&self) -> Option<About> {
        self.open.map(|(_, about)| about)
    }

    /// Whether something that shows changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// The rows, and whether each is selected and pressed.
    pub fn rows(&self) -> impl Iterator<Item = (Row, bool, bool)> + '_ {
        let rows = self.about().into_iter().flat_map(|about| about.rows());
        rows.enumerate().map(|(at, (row, _))| {
            let selected = self.selected == Some(at);
            (row, selected, selected && self.pressed == Some(Some(at)))
        })
    }

    /// Where it is, if it is open: beside the pointer, on the side with room.
    pub fn place(&self, output: Output) -> Option<Rect> {
        let (Point(x, y), _) = self.open?;
        let (w, h) = (WIDTH, self.rows().count() as u32 * ROW_HEIGHT);
        let left = x.min(output.width.saturating_sub(w));
        let fits_below = y + h <= output.height;
        let top = if fits_below { y } else { y.saturating_sub(h) };
        Some(Rect(left, top.max(TRUST_MARGIN), w, h))
    }

    pub fn open(&mut self, at: Point, about: About) {
        debug_assert!(about.rows().count() <= MOST_ROWS);
        *self = Self {
            open: about.rows().next().map(|_| (at, about)),
            changed: true,
            captured: self.captured,
            ..Self::default()
        };
    }

    pub fn close(&mut self) {
        self.changed |= self.is_open();
        (self.open, self.selected, self.pressed) = (None, None, None);
    }

    /// The secure attention view opens: the keys that are down come up there.
    pub fn interrupt(&mut self) {
        self.close();
        self.captured = [0; 8];
    }

    fn row_at(&self, output: Output, Point(x, y): Point) -> Option<usize> {
        let place = self.place(output)?;
        place.intersect(Rect(x, y, 1, 1))?;
        Some(((y - place.1) / ROW_HEIGHT) as usize)
    }

    fn select(&mut self, row: Option<usize>) {
        self.changed |= self.selected != row;
        self.selected = row;
    }

    /// The pointer moved.
    pub fn follow(&mut self, output: Output, at: Point) {
        if let Some(row) = self.row_at(output, at) {
            self.select(Some(row));
        }
    }

    fn take(&mut self, row: usize) -> Option<Answer> {
        let answer = self.about()?.rows().nth(row)?.1;
        self.close();
        Some(answer)
    }

    /// The left button. `false`: it is not for the menu.
    pub fn button(&mut self, down: bool, output: Output, at: Point) -> (bool, Option<Answer>) {
        if !self.is_open() {
            return (false, None);
        }
        let row = self.row_at(output, at);
        if down {
            self.select(row);
            self.pressed = Some(row);
            self.changed = true;
            return (true, None);
        }
        let Some(pressed) = self.pressed.take() else {
            return (false, None);
        };
        self.changed = true;
        match (pressed, row) {
            (None, _) => self.close(),
            (Some(pressed), Some(row)) if pressed == row => return (true, self.take(row)),
            _ => {}
        }
        (true, None)
    }

    /// `false`: the key is not for the menu.
    pub fn key(&mut self, event: KeyEvent) -> (bool, Option<Answer>) {
        let bit = 1u64 << (event.scancode % 64);
        let Some(word) = self.captured.get_mut(usize::from(event.scancode) / 64) else {
            return (self.open.is_some(), None);
        };
        let held = *word & bit != 0;
        if !event.pressed {
            *word &= !bit;
            return (held, None);
        }
        if self.open.is_none() {
            // It repeats after the menu closed.
            return (held, None);
        }
        *word |= bit;
        let last = self.rows().count() - 1;
        match event.scancode {
            ESCAPE => self.close(),
            ENTER if !held => {
                let answer = self.selected.and_then(|row| self.take(row));
                return (true, answer);
            }
            UP => self.select(Some(match self.selected {
                None | Some(0) => last,
                Some(row) => row - 1,
            })),
            DOWN => self.select(Some(match self.selected {
                Some(row) if row < last => row + 1,
                _ => 0,
            })),
            _ => {}
        }
        (true, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Output = Output {
        width: 1024,
        height: 768,
    };
    const AT: Point = Point(500, 750);

    fn about() -> About {
        About {
            id: AppId::new("org.kde.kmines"),
            window: Some(3),
            several: false,
            pinned: false,
        }
    }

    fn opened(about: About) -> Popup {
        let mut popup = Popup::default();
        popup.open(AT, about);
        popup
    }

    fn click(popup: &mut Popup, at: Point) -> Option<Answer> {
        assert_eq!(popup.button(true, OUTPUT, at), (true, None));
        let (taken, answer) = popup.button(false, OUTPUT, at);
        assert!(taken);
        answer
    }

    #[test]
    fn each_row_does_what_it_says() {
        let id = about().id;
        for (row, answer) in [
            (0, Answer::Start(id)),
            (1, Answer::Pin(id, true)),
            (2, Answer::Close(3, false)),
        ] {
            let mut popup = opened(about());
            let Rect(x, y, ..) = popup.place(OUTPUT).unwrap();
            let at = Point(x + 9, y + row * ROW_HEIGHT + 9);
            assert_eq!(click(&mut popup, at), Some(answer));
            assert!(!popup.is_open() && popup.place(OUTPUT).is_none());
        }
        let pinned = About {
            pinned: true,
            window: None,
            ..about()
        };
        let rows: Vec<_> = pinned.rows().collect();
        assert_eq!(
            rows[1..],
            [(Row::Text("dock-unpin"), Answer::Pin(id, false))]
        );
        let unknown = About {
            id: AppId::EMPTY,
            several: true,
            ..about()
        };
        let rows: Vec<_> = unknown.rows().collect();
        assert_eq!(
            rows,
            [(Row::Text("dock-close-all"), Answer::Close(3, true))]
        );
        for label in ["dock-pin", "dock-unpin", "dock-close", "dock-close-all"] {
            assert_ne!(crate::i18n::text(label), label);
        }
    }

    #[test]
    fn it_is_on_the_screen_and_a_click_beside_it_only_closes_it() {
        for at in [Point(0, 0), Point(1023, 0), Point(1023, 767), AT] {
            let mut popup = Popup::default();
            popup.open(at, about());
            let Rect(x, y, w, h) = popup.place(OUTPUT).unwrap();
            assert!(x + w <= OUTPUT.width && y + h <= OUTPUT.height);
        }
        let mut popup = opened(about());
        assert_eq!(click(&mut popup, Point(5, 300)), None);
        assert!(!popup.is_open() && popup.take_changed());
        // The press was before it opened.
        let mut popup = opened(about());
        assert_eq!(popup.button(false, OUTPUT, AT), (false, None));
        // A press that is moved to another row does nothing.
        let Rect(x, y, ..) = popup.place(OUTPUT).unwrap();
        popup.button(true, OUTPUT, Point(x, y));
        let released = popup.button(false, OUTPUT, Point(x, y + ROW_HEIGHT));
        assert_eq!(released, (true, None));
        assert!(popup.is_open());
    }

    #[test]
    fn the_row_under_the_pointer_is_the_one_that_enter_takes() {
        let mut popup = opened(about());
        let Rect(x, y, ..) = popup.place(OUTPUT).unwrap();
        popup.follow(OUTPUT, Point(x + 9, y + ROW_HEIGHT + 9));
        popup.follow(OUTPUT, Point(5, 5));
        let rows: Vec<_> = popup.rows().map(|(_, selected, _)| selected).collect();
        assert_eq!(rows, [false, true, false]);
        popup.key(KeyEvent {
            scancode: DOWN,
            pressed: true,
        });
        // The secure attention view hears the key come up.
        popup.interrupt();
        let up = KeyEvent {
            scancode: DOWN,
            pressed: false,
        };
        assert_eq!(popup.key(up), (false, None));
        assert!(!popup.is_open());
    }

    #[test]
    fn keys_choose_and_belong_to_it() {
        let mut popup = opened(about());
        let key = |popup: &mut Popup, scancode| {
            let [down, up] = [true, false].map(|pressed| popup.key(KeyEvent { scancode, pressed }));
            assert!(down.0 && up.0);
            down.1
        };
        assert_eq!(key(&mut popup, ENTER), None);
        assert!(popup.is_open());
        assert_eq!(key(&mut popup, UP), None);
        assert_eq!(key(&mut popup, DOWN), None);
        assert_eq!(key(&mut popup, DOWN), None);
        let answer = Answer::Pin(about().id, true);
        assert_eq!(key(&mut popup, ENTER), Some(answer));
        let enter = KeyEvent {
            scancode: ENTER,
            pressed: true,
        };
        assert_eq!(popup.key(enter), (false, None));
        popup.open(AT, about());
        key(&mut popup, ESCAPE);
        assert!(!popup.is_open());
    }
}

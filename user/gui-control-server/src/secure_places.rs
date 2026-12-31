// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where everything in the view behind Ctrl+Alt+Del is, in logical pixels: one panel in the
//! middle of the screen. Drawing and clicks both ask here.
//!
//! The panel grows upwards when something is asked. The buttons never move, so that nobody who
//! aims at one hits another.
#![forbid(unsafe_code)]

use crate::rect::Rect;

/// What is above the buttons.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Question {
    None,
    /// Two lines and a note.
    Lines,
    /// The same with a field to type in.
    Field,
}

/// A button's place: its row, counted from the top one, and whether it is the right one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slot(pub u32, pub bool);

#[derive(Clone, Copy, Debug)]
pub struct Places {
    /// The whole screen's size.
    screen: (u32, u32),
    desktop: bool,
    /// How much higher a question is because it has more lines.
    more: u32,
}

pub const WIDTH: u32 = 472;
pub const HEADER: u32 = 32;
pub const PADDING: u32 = 12;
/// What a line of text has room for.
pub const INSIDE: u32 = WIDTH - 2 * PADDING;
#[cfg(target_os = "none")]
pub const RADIUS: u32 = 12;
pub const LINE: u32 = 2;
const BUTTON: (u32, u32) = ((INSIDE - 8) / 2, 28);
/// From the first row of buttons to the panel's bottom, with and without a desktop to go back to.
const BUTTONS: u32 = 112;
const POWER_ONLY: u32 = BUTTON.1 + PADDING;
/// Between the header and the buttons.
const LINES: u32 = 72;
const FIELD: u32 = 120;
/// The height of a line of text.
const ROW: u32 = 16;
/// The most lines between a question's title and what comes below, on the smallest screen and on one with room for more.
const FEWEST: u32 = 4;
const MOST: u32 = toren_ask::LINES_MAX as u32;

impl Places {
    pub fn new(width: u32, height: u32, desktop: bool) -> Self {
        Self {
            screen: (width, height),
            desktop,
            more: 0,
        }
    }

    /// For a question with this many lines below its title, instead of one.
    pub fn with_lines(mut self, lines: usize) -> Self {
        self.more = ROW * (lines as u32).clamp(1, self.most_lines()) - ROW;
        self
    }

    /// How many lines a question can have on this screen.
    pub fn most_lines(&self) -> u32 {
        let room = self.screen.1.saturating_sub(8 + HEADER + FIELD + BUTTONS);
        (1 + room / ROW).clamp(FEWEST, MOST)
    }

    fn left(&self) -> u32 {
        self.screen.0.saturating_sub(WIDTH) / 2
    }

    /// The top of the first row of buttons.
    fn buttons(&self) -> u32 {
        let (above, below) = if self.desktop {
            (HEADER + FIELD, BUTTONS)
        } else {
            (HEADER + PADDING, POWER_ONLY)
        };
        // The first eight rows are the marker's. The highest question fits also on the smallest screen.
        let middle = 8 + self.screen.1.saturating_sub(8 + above + below) / 2 + above;
        let highest = if self.desktop {
            8 + above + ROW * (self.most_lines() - 1)
        } else {
            0
        };
        middle.max(highest)
    }

    pub fn panel(&self, question: Question) -> Rect {
        let above = match question {
            // Files asks only where there is a desktop.
            _ if !self.desktop => PADDING,
            Question::None => PADDING,
            Question::Lines => LINES + self.more,
            Question::Field => FIELD + self.more,
        } + HEADER;
        let below = if self.desktop { BUTTONS } else { POWER_ONLY };
        Rect(self.left(), self.buttons() - above, WIDTH, above + below)
    }

    pub fn button(&self, Slot(row, right): Slot) -> Rect {
        // Without a desktop only the row with the power buttons is left. With one, a line lies
        // between the first row and the others.
        let down = match row {
            _ if !self.desktop => 0,
            0 => 0,
            row => 7 + row * (BUTTON.1 + 5),
        };
        let x = self.left() + PADDING + if right { BUTTON.0 + 8 } else { 0 };
        Rect(x, self.buttons() + down, BUTTON.0, BUTTON.1)
    }

    /// The line between the answer and what else the view can do.
    pub fn separator(&self) -> Option<Rect> {
        let y = self.buttons() + BUTTON.1 + 5;
        self.desktop
            .then_some(Rect(self.left() + PADDING, y, INSIDE, 1))
    }

    fn line(&self, question: Question, down: u32, height: u32) -> Rect {
        let y = self.panel(question).1 + HEADER + down;
        Rect(self.left() + PADDING, y, INSIDE, height)
    }

    pub fn title(&self, question: Question) -> Rect {
        self.line(question, 4, 22)
    }

    /// The lines below the title.
    pub fn detail(&self, question: Question, line: usize) -> Rect {
        self.line(question, 27 + ROW * line as u32, ROW)
    }

    /// Where the password is typed.
    pub fn field(&self) -> Rect {
        self.line(Question::Field, 47 + self.more, 30)
    }

    /// What went wrong the last time.
    pub fn note(&self, question: Question) -> Rect {
        let down = if question == Question::Field { 81 } else { 47 };
        self.line(question, down + self.more, ROW)
    }

    pub fn caps(&self) -> Rect {
        self.line(Question::Field, 98 + self.more, ROW)
    }

    /// Everything between the header and the line: what changes with an answer.
    pub fn answers(&self, question: Question) -> Rect {
        let Rect(x, y, w, _) = self.line(question, 0, 0);
        Rect(x, y, w, self.buttons() + BUTTON.1 - y)
    }

    /// What changes when a letter is typed.
    pub fn typed(&self) -> Rect {
        let (field, caps) = (self.field(), self.caps());
        Rect(field.0, field.1, INSIDE, caps.1 + caps.3 - field.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `scale::LEAST`, 1024x768 at 200 % and larger ones.
    const SCREENS: [(u32, u32); 5] = [
        (480, 320),
        (512, 384),
        (640, 480),
        (1280, 800),
        (3840, 2160),
    ];
    const QUESTIONS: [Question; 3] = [Question::None, Question::Lines, Question::Field];
    const SLOTS: [Slot; 5] = [
        Slot(0, false),
        Slot(0, true),
        Slot(1, false),
        Slot(1, true),
        Slot(2, false),
    ];

    fn most(width: u32, height: u32) -> usize {
        Places::new(width, height, true).most_lines() as usize
    }

    #[test]
    fn all_but_the_smallest_screens_have_room_for_the_longest_question() {
        assert_eq!(SCREENS.map(|(w, h)| most(w, h)), [4, 8, 8, 8, 8]);
    }

    fn holds(outer: Rect, inner: Rect) -> bool {
        outer.intersect(inner) == Some(inner)
    }

    #[test]
    fn everything_is_in_the_panel_and_nothing_overlaps() {
        let screens = SCREENS
            .into_iter()
            .flat_map(|(w, h)| (1..=most(w, h)).map(move |n| ((w, h), n)));
        for ((w, h), lines) in screens {
            let places = Places::new(w, h, true).with_lines(lines);
            for question in QUESTIONS {
                let panel = places.panel(question);
                assert!(holds(Rect(0, 8, w, h - 8), panel), "{w}x{h}: {panel:?}");
                let Rect(x, y, width, height) = panel;
                for right in [false, true] {
                    assert!(holds(
                        places.answers(question),
                        places.button(Slot(0, right))
                    ));
                }
                let body = Rect(
                    x + LINE,
                    y + HEADER,
                    width - 2 * LINE,
                    height - HEADER - LINE,
                );
                let mut parts: Vec<Rect> = SLOTS.map(|slot| places.button(slot)).to_vec();
                parts.extend(places.separator());
                if question != Question::None {
                    parts.push(places.title(question));
                    parts.extend((0..lines).map(|line| places.detail(question, line)));
                    parts.push(places.note(question));
                    for &part in &parts[SLOTS.len() + 1..] {
                        assert!(holds(places.answers(question), part));
                    }
                }
                if question == Question::Field {
                    parts.extend([places.field(), places.caps()]);
                    assert!(holds(places.typed(), places.note(question)));
                }
                for (at, &part) in parts.iter().enumerate() {
                    assert!(holds(body, part), "{w}x{h} {question:?}: {part:?}");
                    for &other in &parts[..at] {
                        assert_eq!(part.intersect(other), None, "{question:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn without_a_desktop_the_panel_has_one_row() {
        for (w, h) in SCREENS {
            let places = Places::new(w, h, false);
            let panel = places.panel(Question::None);
            assert!(holds(Rect(0, 8, w, h - 8), panel));
            for right in [false, true] {
                assert!(holds(panel, places.button(Slot(1, right))));
            }
            assert_eq!(places.panel(Question::Field), panel);
            assert_eq!(places.separator(), None);
        }
    }

    #[test]
    fn the_buttons_stay_when_a_question_comes() {
        for (w, h) in SCREENS {
            let button = |n| Places::new(w, h, true).with_lines(n).button(Slot(0, false));
            assert_eq!(button(1), button(most(w, h)));
        }
        let places = Places::new(1280, 800, true);
        let bottom = |question| {
            let Rect(_, y, _, h) = places.panel(question);
            y + h
        };
        assert_eq!(bottom(Question::None), bottom(Question::Field));
        assert_eq!(bottom(Question::Lines), bottom(Question::Field));
        assert!(holds(
            places.panel(Question::Field),
            places.panel(Question::Lines)
        ));
        assert!(holds(
            places.panel(Question::Lines),
            places.panel(Question::None)
        ));
    }
}

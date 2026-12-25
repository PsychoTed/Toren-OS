// SPDX-License-Identifier: MIT OR Apache-2.0
//! "Keep this look?" (ADR-0043): the question over the desktop while a theme
//! or a scale is on trial. A trusted surface: the compositor draws it in system colours
//! above every window. The settings service holds the timer, so no answer,
//! or a crash here, brings back what was saved.
#![forbid(unsafe_code)]

use crate::{dialog_guard::DELAY_NS, placement::Point, rect::Rect};
use toren_settings::{Running, Tried};

const WIDTH: u32 = 416;
const HEIGHT: u32 = 72;
const BUTTON_WIDTH: u32 = 192;
const SECOND: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Keep,
    GoBack,
}

/// The buttons with their message IDs.
const BUTTONS: [(Answer, &str); 2] = [
    (Answer::Keep, "trusted-trial-keep"),
    (Answer::GoBack, "trusted-trial-back"),
];

pub struct Panel {
    pub rect: Rect,
    trial: Running,
    shown: u64,
    /// Whole seconds left, as drawn.
    pub seconds: u64,
    /// A press this panel took, and the button it was on.
    pressed: Option<Option<Answer>>,
}

impl Panel {
    pub fn new(trial: Running, now: u64, screen_width: u32, top: u32) -> Self {
        let width = WIDTH.min(screen_width);
        Self {
            rect: Rect((screen_width - width) / 2, top, width, HEIGHT),
            trial,
            shown: now,
            seconds: trial.until.saturating_sub(now).div_ceil(SECOND),
            pressed: None,
        }
    }

    pub fn trial(&self) -> Running {
        self.trial
    }

    /// The message ID of the question.
    pub fn question(&self) -> &'static str {
        match self.trial.tried {
            Tried::Look => "trusted-trial-question",
            Tried::Scale => "trusted-trial-scale",
            Tried::Resolution => "trusted-trial-resolution",
        }
    }

    /// Follow the clock. Returns true if the number changed.
    pub fn tick(&mut self, now: u64) -> bool {
        let seconds = self.trial.until.saturating_sub(now).div_ceil(SECOND);
        core::mem::replace(&mut self.seconds, seconds) != seconds
    }

    /// When the number changes next, or the trial ends.
    pub fn next(&self) -> u64 {
        self.trial.until - self.seconds.saturating_sub(1) * SECOND
    }

    pub fn buttons(&self) -> impl Iterator<Item = (Rect, Answer, &'static str)> + use<> {
        let Rect(x, y, width, _) = self.rect;
        let button = BUTTON_WIDTH.min(width.saturating_sub(24) / 2);
        (0..).zip(BUTTONS).map(move |(index, (answer, label))| {
            let left = x + 8 + index * (width - 16 - button);
            (Rect(left, y + 40, button, 24), answer, label)
        })
    }

    fn contains(rect: Rect, Point(x, y): Point) -> bool {
        rect.intersect(Rect(x, y, 1, 1)).is_some()
    }

    /// A left press or release made at `time`. Returns whether the panel took
    /// it, and the answer a whole click gives.
    pub fn button(&mut self, pressed: bool, at: Point, time: u64) -> (bool, Option<Answer>) {
        let on = self
            .buttons()
            .find(|&(rect, ..)| Self::contains(rect, at))
            .map(|(_, answer, _)| answer);
        if pressed {
            if !Self::contains(self.rect, at) {
                return (false, None);
            }
            // An app chooses when a trial starts: a click meant for what was
            // here before must not answer (as GUI-171).
            self.pressed = Some(on.filter(|_| self.ready(time)));
            return (true, None);
        }
        match self.pressed.take() {
            Some(from) => (true, from.filter(|_| from == on)),
            None => (false, None),
        }
    }

    /// Whether the user has had time to see the question.
    pub fn ready(&self, time: u64) -> bool {
        time >= self.shown.saturating_add(DELAY_NS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 100 * SECOND;

    fn trial(until: u64) -> Running {
        let tried = Tried::Look;
        Running { until, tried }
    }

    fn panel() -> Panel {
        Panel::new(trial(NOW + 15 * SECOND), NOW, 640, 32)
    }

    fn centre(answer: Answer) -> Point {
        let (Rect(x, y, w, h), ..) = panel().buttons().find(|b| b.1 == answer).unwrap();
        Point(x + w / 2, y + h / 2)
    }

    #[test]
    fn counts_down_whole_seconds_to_the_end() {
        let mut panel = panel();
        let mut now = NOW;
        for left in (0..15).rev() {
            assert_eq!(panel.seconds, left + 1);
            assert!(!panel.tick(panel.next() - 1));
            now = panel.next();
            assert!(panel.tick(now));
        }
        assert_eq!((panel.seconds, now), (0, panel.trial().until));
    }

    #[test]
    fn only_a_whole_click_made_after_the_question_showed_answers() {
        let later = NOW + DELAY_NS;
        for answer in [Answer::Keep, Answer::GoBack] {
            let at = centre(answer);
            let mut panel = panel();
            assert_eq!(panel.button(true, at, later - 1), (true, None));
            assert_eq!(panel.button(false, at, later), (true, None));
            assert_eq!(panel.button(true, at, later), (true, None));
            assert_eq!(panel.button(false, at, later), (true, Some(answer)));
            assert_eq!(panel.button(false, at, later), (false, None));
        }
        let mut panel = panel();
        panel.button(true, centre(Answer::Keep), later);
        assert_eq!(
            panel.button(false, centre(Answer::GoBack), later),
            (true, None)
        );
        assert_eq!(panel.button(true, Point(1, 300), later), (false, None));
        let Rect(x, y, ..) = panel.rect;
        assert_eq!(panel.button(true, Point(x, y), later), (true, None));
        assert_eq!(panel.button(false, Point(1, 300), later), (true, None));
    }

    #[test]
    fn every_text_fits() {
        for (rect, _, label) in panel().buttons() {
            for text in crate::i18n::all(label) {
                assert_ne!(text, label);
                assert!(text.chars().count() as u32 * 8 <= rect.2 - 8, "{text}");
            }
            assert!(rect.intersect(panel().rect) == Some(rect));
        }
        let questions = [Tried::Look, Tried::Scale, Tried::Resolution].map(|tried| {
            let trial = Running {
                tried,
                ..trial(NOW)
            };
            Panel::new(trial, NOW, 640, 32).question()
        });
        assert_ne!(questions[0], questions[1]);
        assert_ne!(questions[1], questions[2]);
        for text in questions.into_iter().flat_map(crate::i18n::all) {
            assert!(!questions.contains(&text));
            // With the longest number, " 15 s".
            assert!(
                (text.chars().count() as u32 + 5) * 8 <= WIDTH - 24,
                "{text}"
            );
        }
        for width in [1, 200, 416, 7680] {
            let panel = Panel::new(trial(NOW + SECOND), NOW, width, 0);
            assert!(panel.rect.0 + panel.rect.2 <= width);
        }
    }
}

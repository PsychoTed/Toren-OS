// SPDX-License-Identifier: MIT OR Apache-2.0
//! What fingers on a precision touchpad mean: the pointer, clicks, taps and scrolling, as in Windows (#733, John 2027-01-01).
//! Pure: fingers and the time go in, pointer events come out. Distances are in micrometres, so no number belongs to one pad.
//!
//! - **One finger** moves the pointer, faster the faster it moves.
//! - **The button** under the pad is the left one, and the right one with a finger in the lower right corner. A finger that
//!   rests in the strip at the bottom does not move the pointer until it leaves it.
//! - **A tap** is a click, a right click with two fingers or in the lower right corner. A tap followed at once by a finger
//!   that stays drags.
//! - **Two fingers** scroll: what is on the screen follows them.
//! - A palm moves and clicks nothing: what the device itself does not take for a finger, and what begins at the sides,
//!   until it has come in from there.

use crate::precision::{Contact, Frame, MAX_CONTACTS};
use crate::touchpad::ClickHold;

pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;

const MS: u64 = 1_000_000;
/// The strip at the bottom that is the buttons.
const BUTTONS_UM: i32 = 10_000;
/// What begins this near a side may be a palm, and is a finger once it is [`INSIDE_UM`] from it.
const SIDE_UM: i32 = 4_000;
const INSIDE_UM: i32 = 8_000;
/// A finger that has moved less than this has not moved: then it may be a tap.
const TAP_UM: i32 = 1_300;
/// A tap lasts at most this long. A finger that stays longer moves the pointer from [`REST_UM`] on.
const TAP_NS: u64 = 200 * MS;
const REST_UM: i32 = 150;
/// The left button stays down this long after a tap: a finger that comes back within it drags.
const DRAG_NS: u64 = 180 * MS;
/// Two fingers scroll one step of a wheel for each of these.
const STEP_UM: i32 = 4_000;
/// The pointer's pixels for each millimetre: slow for precision up to the first speed (mm a second), then rising to the
/// second.
const SLOW: (i64, i64) = (8, 25);
const FAST: (i64, i64) = (28, 250);

/// One thing for the screen: motion or wheel first, then the buttons as they are from now on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub x: i32,
    pub y: i32,
    pub wheel: i32,
    pub buttons: u8,
}

#[derive(Clone, Copy)]
struct Finger {
    id: u32,
    /// Where it was when its motion last counted, and where it is.
    from: (i32, i32),
    at: (i32, i32),
    /// It has gone far enough from where it began.
    moving: bool,
    /// Taken for a palm for as long as it touches.
    palm: bool,
    /// It began at a side, or in the strip of the buttons, and has not left that.
    side: bool,
    strip: bool,
}

impl Finger {
    fn counts(&self) -> bool {
        !self.palm && !self.side
    }

    fn motion(&self) -> (i32, i32) {
        (self.at.0 - self.from.0, self.at.1 - self.from.1)
    }
}

/// From the first finger down to the last one up.
#[derive(Clone, Copy)]
struct Touch {
    since: u64,
    most: usize,
    /// It cannot be a tap any more: something moved, or the button was pressed.
    spent: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Tap {
    None,
    /// The left button is down after a tap, until then.
    Clicked(u64),
    /// A finger came back in time: the button stays down until it leaves.
    Dragging,
}

pub struct Gestures {
    width: i32,
    height: i32,
    fingers: [Option<Finger>; MAX_CONTACTS],
    touch: Option<Touch>,
    tap: Tap,
    /// The pad's own button, as what it was pressed.
    pressed: u8,
    /// The fingers that counted in the last frame.
    count: usize,
    /// What is left of a step of the wheel, in micrometres.
    wheel: i32,
    /// What is left of a pixel, in millionths.
    rest: (i64, i64),
    speed: i64,
    last: u64,
    hold: ClickHold,
    /// What was told last.
    buttons: u8,
}

/// The events of one frame: a second tap lets the button go and presses it again.
pub type Events = [Option<Event>; 4];

fn far(motion: (i32, i32), limit: i32) -> bool {
    length(motion) >= i64::from(limit)
}

fn length((x, y): (i32, i32)) -> i64 {
    let square = |v: i32| i64::from(v) * i64::from(v);
    (square(x) + square(y)).isqrt()
}

impl Gestures {
    /// For a pad of this size in micrometres.
    pub fn new(width: u32, height: u32) -> Self {
        Gestures {
            width: width as i32,
            height: height as i32,
            fingers: [None; MAX_CONTACTS],
            touch: None,
            tap: Tap::None,
            pressed: 0,
            count: 0,
            wheel: 0,
            rest: (0, 0),
            speed: 0,
            last: 0,
            hold: ClickHold::new(),
            buttons: 0,
        }
    }

    /// When [`Self::tick`] has something to do although nothing touches the pad.
    pub fn deadline(&self) -> Option<u64> {
        match self.tap {
            Tap::Clicked(until) => Some(until),
            _ => None,
        }
    }

    /// Time has passed: the button of a tap is let go when no finger came back.
    pub fn tick(&mut self, now: u64) -> Option<Event> {
        match self.tap {
            Tap::Clicked(until) if now >= until => {
                self.tap = Tap::None;
                self.tell(0, 0, 0)
            }
            _ => None,
        }
    }

    fn tell(&mut self, x: i32, y: i32, wheel: i32) -> Option<Event> {
        let buttons = self.pressed | if self.tap == Tap::None { 0 } else { LEFT };
        let event = Event {
            x,
            y,
            wheel,
            buttons,
        };
        let news = event
            != Event {
                buttons: self.buttons,
                ..Event::default()
            };
        self.buttons = buttons;
        news.then_some(event)
    }

    pub fn frame(&mut self, frame: &Frame, now: u64) -> Events {
        let mut events = [None; 4];
        events[0] = self.tick(now);
        let ended = self.follow(frame.contacts());
        let count = self.fingers.iter().flatten().filter(|f| f.counts()).count();
        if count > 0 && self.touch.is_none() {
            self.touch = Some(Touch {
                since: now,
                most: 0,
                spent: self.pressed != 0,
            });
            if matches!(self.tap, Tap::Clicked(_)) {
                self.tap = Tap::Dragging;
            }
        }
        let quick = self
            .touch
            .is_some_and(|t| now.saturating_sub(t.since) <= TAP_NS);
        let button = self.button(frame.button);
        if self.tap != Tap::None && (count > 1 || button != 0) {
            // That is something else than a second tap, and the first is over before it begins.
            self.tap = Tap::None;
            events[0] = self.tell(0, 0, 0);
        }
        if let Some(touch) = &mut self.touch {
            touch.most = touch.most.max(count);
            touch.spent |= button != 0;
        }
        if count != self.count {
            // What the fingers do from now on is something new. The one that is left after scrolling moves nothing by leaving.
            (self.count, self.wheel) = (count, 0);
            for finger in self.fingers.iter_mut().flatten() {
                (finger.moving, finger.from) = (false, finger.at);
            }
        }
        let several = self.touch.is_some_and(|t| t.most > 1);
        self.start_moving(if quick || several { TAP_UM } else { REST_UM });
        let (mut motion, mut wheel) = ((0, 0), 0);
        if count == 2 && button == 0 {
            wheel = self.scroll();
        } else if count == 1 || button != 0 {
            // With the button down one finger may hold it while another moves.
            motion = self.pointer(now);
        }
        for finger in self.fingers.iter_mut().flatten() {
            if finger.moving || !finger.counts() {
                finger.from = finger.at;
            }
        }
        self.last = now;
        let (x, y) = self.hold.filter(button, motion.0, motion.1, now);
        self.pressed = button;
        events[1] = self.tell(x, y, wheel);
        if count == 0
            && let Some(touch) = self.touch.take()
        {
            let dragged = self.tap == Tap::Dragging;
            self.tap = Tap::None;
            events[2] = self.tell(0, 0, 0);
            if let Some(at) = ended
                && !touch.spent
                && quick
            {
                match touch.most {
                    1 if !self.corner(at) => {
                        self.tap = Tap::Clicked(now + DRAG_NS);
                        events[3] = self.tell(0, 0, 0);
                    }
                    // A right click drags nothing, so it is over at once.
                    1 | 2 if !dragged => {
                        let buttons = RIGHT;
                        events[2] = Some(Event {
                            buttons,
                            ..Event::default()
                        });
                        events[3] = Some(Event::default());
                    }
                    _ => {}
                }
            }
        }
        events
    }

    /// Bring the fingers up to date. Where the last one was that left now, if it counted.
    fn follow(&mut self, contacts: &[Contact]) -> Option<(i32, i32)> {
        let mut ended = None;
        for slot in &mut self.fingers {
            if let Some(finger) = slot
                && !contacts.iter().any(|c| c.touching && c.id == finger.id)
            {
                ended = finger.counts().then_some(finger.at).or(ended);
                *slot = None;
            }
        }
        for contact in contacts.iter().filter(|c| c.touching) {
            let at = (contact.x, contact.y);
            let sides = |near: i32| at.0 < near || at.0 > self.width - near;
            let strip = at.1 > self.height - BUTTONS_UM;
            let known = self
                .fingers
                .iter_mut()
                .flatten()
                .find(|f| f.id == contact.id);
            if let Some(finger) = known {
                finger.at = at;
                finger.palm |= !contact.confident;
                finger.strip &= strip;
                if finger.side && !sides(INSIDE_UM) {
                    (finger.side, finger.from) = (false, at);
                }
            } else if let Some(free) = self.fingers.iter_mut().find(|f| f.is_none()) {
                *free = Some(Finger {
                    id: contact.id,
                    from: at,
                    at,
                    moving: false,
                    palm: !contact.confident,
                    side: sides(SIDE_UM),
                    strip,
                });
            }
        }
        ended
    }

    /// The lower right corner, which is the right button.
    fn corner(&self, (x, y): (i32, i32)) -> bool {
        y > self.height - BUTTONS_UM && x > self.width / 2
    }

    /// Which button is down. What it is decides itself when it goes down, and stays until it is let go.
    fn button(&self, down: bool) -> u8 {
        if !down {
            return 0;
        }
        if self.pressed != 0 {
            return self.pressed;
        }
        let low = |f: &&Finger| !f.palm && f.at.1 > self.height - BUTTONS_UM;
        let mut fingers = self.fingers.iter().flatten().filter(low).peekable();
        if fingers.peek().is_some() && fingers.all(|f| self.corner(f.at)) {
            RIGHT
        } else {
            LEFT
        }
    }

    /// Fingers that have gone far enough begin to count, from here: the pointer does not jump.
    fn start_moving(&mut self, limit: i32) {
        let strip_waits = self.count == 1;
        for finger in self.fingers.iter_mut().flatten() {
            let waits = finger.strip && strip_waits;
            if !finger.moving && finger.counts() && !waits && far(finger.motion(), limit) {
                (finger.moving, finger.from) = (true, finger.at);
                if let Some(touch) = &mut self.touch {
                    touch.spent = true;
                }
            }
        }
    }

    /// The steps of the wheel for two fingers. Down on the pad is up for the wheel: the page follows the fingers.
    fn scroll(&mut self) -> i32 {
        let moving = self
            .fingers
            .iter()
            .flatten()
            .filter(|f| f.moving && f.counts());
        self.wheel += moving.map(|f| f.motion().1).sum::<i32>() / 2;
        let steps = self.wheel / STEP_UM;
        self.wheel -= steps * STEP_UM;
        steps
    }

    /// The pointer's motion in pixels, from the finger that moved most.
    fn pointer(&mut self, now: u64) -> (i32, i32) {
        let moving = self
            .fingers
            .iter()
            .flatten()
            .filter(|f| f.moving && f.counts());
        let Some((x, y)) = moving.map(Finger::motion).max_by_key(|m| length(*m)) else {
            self.speed = 0;
            return (0, 0);
        };
        // Micrometres a millisecond are millimetres a second. Reports come every 7 to 15 ms; after a pause one counts as such.
        let ms = (now.saturating_sub(self.last) / MS).clamp(4, 20) as i64;
        self.speed = (self.speed + length((x, y)) / ms) / 2;
        let between = (self.speed - SLOW.1).clamp(0, FAST.1 - SLOW.1);
        // Thousandths of a pixel for each millimetre.
        let gain = SLOW.0 * 1000 + (FAST.0 - SLOW.0) * 1000 * between / (FAST.1 - SLOW.1);
        let step = |rest: &mut i64, um: i32| {
            *rest += i64::from(um) * gain;
            let pixels = *rest / 1_000_000;
            *rest -= pixels * 1_000_000;
            pixels as i32
        };
        (step(&mut self.rest.0, x), step(&mut self.rest.1, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pad of 100 by 60 mm.
    const PAD: (u32, u32) = (100_000, 60_000);

    fn finger(id: u32, x: i32, y: i32) -> Contact {
        Contact {
            id,
            x: x * 100,
            y: y * 100,
            touching: true,
            confident: true,
        }
    }

    struct Pad {
        gestures: Gestures,
        now: u64,
        told: Vec<Event>,
    }

    impl Pad {
        fn new() -> Self {
            Pad {
                gestures: Gestures::new(PAD.0, PAD.1),
                now: 1_000 * MS,
                told: Vec::new(),
            }
        }

        /// A frame 8 ms after the last, with fingers at tenths of a millimetre.
        fn fingers(&mut self, contacts: &[Contact], button: bool) -> &mut Self {
            self.now += 8 * MS;
            let events = self.gestures.frame(&Frame::of(contacts, button), self.now);
            self.told.extend(events.into_iter().flatten());
            self
        }

        fn up(&mut self) -> &mut Self {
            self.fingers(&[], false)
        }

        /// As the driver does: wakes at the deadline.
        fn wait(&mut self, ms: u64) -> &mut Self {
            self.now += ms * MS;
            if self.gestures.deadline().is_some_and(|at| at <= self.now) {
                self.told.extend(self.gestures.tick(self.now));
            }
            self
        }

        fn buttons(&mut self) -> Vec<u8> {
            let mut seen = vec![0];
            for event in self.told.drain(..) {
                if *seen.last().unwrap() != event.buttons {
                    seen.push(event.buttons);
                }
            }
            seen
        }

        fn sum(&mut self) -> (i32, i32, i32) {
            let sum = self
                .told
                .iter()
                .fold((0, 0, 0), |s, e| (s.0 + e.x, s.1 + e.y, s.2 + e.wheel));
            self.told.clear();
            sum
        }
    }

    #[test]
    fn a_tap_clicks_and_two_taps_click_twice() {
        let mut pad = Pad::new();
        pad.fingers(&[finger(1, 500, 300)], false).wait(50);
        pad.fingers(&[finger(1, 505, 303)], false).up();
        // The button is down at once, and let go when no finger comes back.
        assert_eq!(
            pad.told,
            [Event {
                buttons: LEFT,
                ..Event::default()
            }]
        );
        pad.wait(100);
        assert_eq!(pad.buttons(), [0, LEFT]);
        pad.wait(100);
        assert_eq!(pad.told, [Event::default()]);
        pad.told.clear();
        for id in 1..3 {
            pad.fingers(&[finger(id, 500, 300)], false)
                .wait(40)
                .up()
                .wait(60);
        }
        pad.wait(200);
        assert_eq!(pad.buttons(), [0, LEFT, 0, LEFT, 0]);
        // A finger that rests, or moves, is no tap.
        pad.fingers(&[finger(1, 500, 300)], false)
            .wait(300)
            .up()
            .wait(300);
        pad.fingers(&[finger(1, 500, 300)], false);
        pad.fingers(&[finger(1, 520, 300)], false).up().wait(300);
        assert_eq!(pad.buttons(), [0]);
    }

    #[test]
    fn a_tap_and_a_finger_that_stays_drag() {
        let mut pad = Pad::new();
        pad.fingers(&[finger(1, 300, 300)], false).up().wait(50);
        for x in 0..40 {
            pad.fingers(&[finger(2, 300 + x * 5, 300)], false);
        }
        assert!(pad.told[1..].iter().all(|e| e.buttons == LEFT));
        assert!(pad.told.iter().map(|e| e.x).sum::<i32>() > 100);
        pad.up();
        assert_eq!(pad.told.last().unwrap().buttons, 0);
        pad.told.clear();
        pad.wait(300);
        assert_eq!(pad.buttons(), [0]);
    }

    #[test]
    fn two_fingers_or_the_lower_right_corner_are_the_right_button() {
        let mut pad = Pad::new();
        let (a, b) = (finger(1, 400, 300), finger(2, 600, 310));
        // They neither land nor leave at the same moment.
        pad.fingers(&[a], false)
            .fingers(&[a, b], false)
            .fingers(&[b], false)
            .up();
        assert_eq!(pad.buttons(), [0, RIGHT, 0]);
        pad.fingers(&[finger(3, 800, 560)], false).up();
        assert_eq!(pad.buttons(), [0, RIGHT, 0]);
        pad.fingers(&[finger(3, 800, 560)], true).wait(400).up();
        assert_eq!(pad.buttons(), [0, RIGHT, 0]);
        // Anywhere else, and with a second finger that aims, it is the left one.
        pad.fingers(&[finger(3, 800, 300)], true).up();
        assert_eq!(pad.buttons(), [0, LEFT, 0]);
        pad.fingers(&[a, finger(4, 300, 570)], true).up();
        assert_eq!(pad.buttons(), [0, LEFT, 0]);
        pad.fingers(&[finger(5, 300, 570), finger(6, 800, 570)], true)
            .up();
        assert_eq!(pad.buttons(), [0, LEFT, 0]);
        // It stays the one it was when the finger goes elsewhere.
        pad.fingers(&[finger(3, 800, 560)], true);
        pad.fingers(&[finger(3, 200, 200)], true).up();
        assert_eq!(pad.buttons(), [0, RIGHT, 0]);
    }

    #[test]
    fn a_press_right_after_a_tap_is_a_second_click() {
        let mut pad = Pad::new();
        pad.fingers(&[finger(1, 500, 300)], false).up().wait(30);
        pad.fingers(&[finger(2, 500, 300)], true)
            .wait(50)
            .up()
            .wait(300);
        assert_eq!(pad.buttons(), [0, LEFT, 0, LEFT, 0]);
    }

    #[test]
    fn a_slow_finger_moves_the_pointer_finely_and_a_fast_one_far() {
        let mut pad = Pad::new();
        let mut go = |step: i32| {
            pad.fingers(&[finger(1, 200, 300)], false).wait(300);
            for n in 1..=100 / step {
                pad.fingers(&[finger(1, 200 + n * step, 300)], false);
            }
            pad.up();
            pad.sum()
        };
        // Ten millimetres, at 12 and at 250 mm a second.
        let (slow, fast) = (go(1).0, go(20).0);
        assert!((70..=80).contains(&slow), "{slow}");
        assert!(fast > 2 * slow && fast < 4 * slow, "{fast}");
    }

    #[test]
    fn a_rest_that_trembles_moves_nothing_and_small_steps_are_not_lost() {
        let mut pad = Pad::new();
        for n in 0..100 {
            pad.fingers(&[finger(1, 500 + n % 2, 300)], false);
        }
        assert_eq!(pad.sum(), (0, 0, 0));
        // A tenth of a millimetre at a time, each less than a pixel.
        for n in 0..50 {
            pad.fingers(&[finger(1, 500, 300 - n)], false);
        }
        assert!((-40..=-36).contains(&pad.sum().1));
    }

    #[test]
    fn two_fingers_scroll_and_the_last_one_leaves_the_pointer_alone() {
        let mut pad = Pad::new();
        for n in 0..=50 {
            pad.fingers(
                &[finger(1, 400, 200 + n * 5), finger(2, 600, 210 + n * 5)],
                false,
            );
        }
        // 25 mm down, of which the first 1.5 only begin it.
        assert_eq!(pad.sum(), (0, 0, 5));
        for n in 0..50 {
            pad.fingers(
                &[finger(1, 400, 450 - n * 5), finger(2, 600, 460 - n * 5)],
                false,
            );
        }
        // Back up: what was left of the last step is taken back first.
        assert_eq!(pad.sum(), (0, 0, -5));
        pad.fingers(&[finger(2, 606, 215)], false).up().wait(300);
        assert_eq!((pad.sum(), pad.buttons()), ((0, 0, 0), vec![0]));
    }

    #[test]
    fn the_strip_of_the_buttons_and_palms_move_nothing() {
        let mut pad = Pad::new();
        // A thumb on the buttons, until it goes up from there.
        for x in 0..50 {
            pad.fingers(&[finger(1, 300 + x * 4, 560)], false);
        }
        assert_eq!(pad.sum(), (0, 0, 0));
        for y in 0..50 {
            pad.fingers(&[finger(1, 500, 560 - y * 4)], false);
        }
        assert!(pad.sum().1 < -50);
        pad.up();
        // What the pad calls a palm, also when it thinks so only later: neither motion nor a tap.
        let palm = |x| Contact {
            confident: false,
            ..finger(2, x, 300)
        };
        pad.fingers(&[finger(2, 500, 300)], false)
            .fingers(&[palm(500)], false);
        pad.fingers(&[finger(2, 700, 300)], false).up().wait(300);
        assert_eq!(pad.buttons(), [0]);
        // At the side: nothing until it has come in.
        for y in 0..50 {
            pad.fingers(&[finger(3, 20, 100 + y * 5)], false);
        }
        assert_eq!(pad.sum(), (0, 0, 0));
        for x in 0..50 {
            pad.fingers(&[finger(3, 20 + x * 5, 350)], false);
        }
        assert!(pad.sum().0 > 100);
        // A palm beside a finger does not turn its motion into scrolling.
        pad.up();
        for x in 0..50 {
            pad.fingers(&[palm(100), finger(4, 300 + x * 5, 300)], false);
        }
        let (x, _, wheel) = pad.sum();
        assert!(x > 100 && wheel == 0);
    }

    #[test]
    fn one_finger_holds_the_button_while_another_drags() {
        let mut pad = Pad::new();
        let thumb = finger(1, 300, 570);
        pad.fingers(&[thumb], false).fingers(&[thumb], true);
        for x in 0..50 {
            pad.fingers(&[thumb, finger(2, 300 + x * 5, 200)], true);
        }
        assert!(pad.told.iter().all(|e| e.wheel == 0));
        let last = *pad.told.last().unwrap();
        assert_eq!(last.buttons, LEFT);
        assert!(pad.sum().0 > 100);
        pad.fingers(&[thumb], false).up().wait(300);
        assert_eq!(pad.told.last().unwrap().buttons, 0);
    }

    #[test]
    fn anything_a_device_says_ends_with_no_button_down() {
        let mut state = 0x2545_f491u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        let mut pad = Pad::new();
        for _ in 0..20_000 {
            let contacts: Vec<_> = (0..next() % 6)
                .map(|_| Contact {
                    id: next() % 7,
                    x: (next() % 100_001) as i32,
                    y: (next() % 60_001) as i32,
                    touching: next() % 4 != 0,
                    confident: next() % 8 != 0,
                })
                .take(MAX_CONTACTS)
                .collect();
            pad.wait(u64::from(next() % 300));
            pad.fingers(&contacts, next() % 5 == 0);
        }
        pad.up().wait(1000);
        assert_eq!(pad.told.last().unwrap().buttons, 0);
    }
}

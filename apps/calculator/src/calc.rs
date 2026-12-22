// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calculator: state, messages and view (ADR-0033's declarative model).
//!
//! It works like a desk calculator: operations run left to right as they
//! are entered (`2 + 3 × 4 =` is 20), `=` repeats the last operation, `%`
//! takes a percentage of the first number for `+` and `−`.

use crate::decimal::{DIGITS, Decimal, Fault};
use crate::ids;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Modifiers, Named, Role, Task, Text, TextSize, WindowSpec,
    button, column, grid, label,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl Op {
    /// Mathematical signs, the same in every language.
    fn sign(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "\u{2212}",
            Self::Multiply => "\u{d7}",
            Self::Divide => "\u{f7}",
        }
    }

    fn apply(self, a: Decimal, b: Decimal) -> Result<Decimal, Fault> {
        match self {
            Self::Add => a.add(b),
            Self::Subtract => a.sub(b),
            Self::Multiply => a.mul(b),
            Self::Divide => a.div(b),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    Digit(u8),
    Point,
    Op(Op),
    Equals,
    Percent,
    Negate,
    /// C: everything.
    Clear,
    /// CE: only the number being typed.
    ClearEntry,
    Backspace,
}

#[derive(Debug, Default)]
pub struct Calculator {
    /// The number being typed, as typed (`-`, digits, `.`).
    entry: Option<String>,
    /// The value shown when nothing is being typed.
    value: Decimal,
    /// The left operand and its operation, waiting for the right one.
    pending: Option<(Decimal, Op)>,
    /// What `=` repeats.
    last: Option<(Op, Decimal)>,
    fault: Option<Fault>,
}

impl Calculator {
    /// The number the display shows, in Rust's format (`.`), or the fault.
    pub fn display(&self) -> Result<String, Fault> {
        match (self.fault, &self.entry) {
            (Some(fault), _) => Err(fault),
            (None, Some(entry)) => Ok(entry.clone()),
            (None, None) => Ok(self.value.to_string()),
        }
    }

    fn current(&self) -> Decimal {
        self.entry
            .as_deref()
            .and_then(Decimal::parse)
            .unwrap_or(self.value)
    }

    fn settle(&mut self, result: Result<Decimal, Fault>) {
        match result {
            Ok(value) => self.value = value,
            Err(fault) => {
                *self = Self::default();
                self.fault = Some(fault);
            }
        }
    }

    fn digits_typed(entry: &str) -> u32 {
        entry.bytes().filter(u8::is_ascii_digit).count() as u32
    }

    pub fn press(&mut self, message: Msg) {
        if self.fault.is_some() {
            // After an error, only a new number or a clear starts over.
            match message {
                Msg::Digit(_) | Msg::Point | Msg::Clear | Msg::ClearEntry => {
                    *self = Self::default()
                }
                _ => return,
            }
        }
        match message {
            Msg::Digit(digit) => {
                let entry = self.entry.get_or_insert_with(String::new);
                if Self::digits_typed(entry) >= DIGITS {
                    return;
                }
                match entry.as_str() {
                    "0" => entry.clear(),
                    "-0" => entry.truncate(1),
                    _ => {}
                }
                entry.push(char::from(b'0' + digit.min(9)));
            }
            Msg::Point => {
                let entry = self.entry.get_or_insert_with(String::new);
                if entry.is_empty() || entry == "-" {
                    entry.push('0');
                }
                if !entry.contains('.') {
                    entry.push('.');
                }
            }
            Msg::Op(op) => {
                let typed = self.entry.take();
                match (self.pending, typed) {
                    // `5 + ×`: the newer operation replaces the older one.
                    (Some((left, _)), None) => self.pending = Some((left, op)),
                    (Some((left, previous)), Some(entry)) => {
                        let right = Decimal::parse(&entry).unwrap_or(Decimal::ZERO);
                        self.settle(previous.apply(left, right));
                        if self.fault.is_none() {
                            self.pending = Some((self.value, op));
                        }
                    }
                    (None, typed) => {
                        if let Some(entry) = typed {
                            self.value = Decimal::parse(&entry).unwrap_or(Decimal::ZERO);
                        }
                        self.pending = Some((self.value, op));
                    }
                }
            }
            Msg::Equals => {
                let right = self.current();
                self.entry = None;
                if let Some((left, op)) = self.pending.take() {
                    self.last = Some((op, right));
                    self.settle(op.apply(left, right));
                } else if let Some((op, right)) = self.last {
                    self.settle(op.apply(self.value, right));
                } else {
                    self.value = right;
                }
            }
            Msg::Percent => {
                let hundred = Decimal::parse("100").unwrap_or(Decimal::ZERO);
                let x = self.current();
                let result = match self.pending {
                    // 200 + 10 % = 220: ten percent of the first number.
                    Some((left, Op::Add | Op::Subtract)) => {
                        left.mul(x).and_then(|p| p.div(hundred))
                    }
                    _ => x.div(hundred),
                };
                match result {
                    Ok(value) => self.entry = Some(value.to_string()),
                    Err(fault) => self.settle(Err(fault)),
                }
            }
            Msg::Negate => match &mut self.entry {
                Some(entry) => {
                    if entry.starts_with('-') {
                        entry.remove(0);
                    } else {
                        entry.insert(0, '-');
                    }
                }
                None => self.value = self.value.neg(),
            },
            Msg::Clear => *self = Self::default(),
            Msg::ClearEntry => self.entry = Some(String::from("0")),
            Msg::Backspace => {
                if let Some(entry) = &mut self.entry {
                    entry.pop();
                    if entry.is_empty() || entry == "-" {
                        *entry = String::from("0");
                    }
                }
            }
        }
    }
}

impl App for Calculator {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::CALCULATOR_TITLE)
    }

    /// Portrait, like a desk calculator. Esc clears, so only F11 leaves
    /// fullscreen.
    fn window(&self) -> WindowSpec {
        WindowSpec::new(320, 440).min(240, 320).uses_escape()
    }

    fn update(&mut self, message: Msg) -> Task {
        self.press(message);
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        let display = match self.display() {
            Ok(number) => Text::decimal(number),
            Err(Fault::DivideByZero) => Text::id(ids::ERROR_DIVIDE_BY_ZERO),
            Err(Fault::Overflow) => Text::id(ids::ERROR_OVERFLOW),
        };
        // The pending operation: data (a number and a sign), not text.
        let pending = match self.pending {
            Some((left, op)) => Text::decimal(left.to_string() + " " + op.sign()),
            None => Text::data(String::new()),
        };
        let digit = |d: u8| button(Text::data(d.to_string())).on_press(Msg::Digit(d));
        let sign = |s: &str, m: Msg| button(Text::data(s)).on_press(m);
        let op = |o: Op| sign(o.sign(), Msg::Op(o));
        let keys: Vec<Element<Msg>> = vec![
            button(Text::id(ids::CLEAR)).on_press(Msg::Clear),
            button(Text::id(ids::CLEAR_ENTRY)).on_press(Msg::ClearEntry),
            sign("\u{b1}", Msg::Negate), // i18n: data, the plus-minus sign
            op(Op::Divide),
            digit(7),
            digit(8),
            digit(9),
            op(Op::Multiply),
            digit(4),
            digit(5),
            digit(6),
            op(Op::Subtract),
            digit(1),
            digit(2),
            digit(3),
            op(Op::Add),
            sign("%", Msg::Percent), // i18n: data, the percent sign
            digit(0),
            // The decimal separator of the user's language.
            button(Text::decimal(".")).on_press(Msg::Point),
            sign("=", Msg::Equals), // i18n: data, the equals sign
        ];
        column(vec![
            label(pending)
                .align(Align::End)
                .size(TextSize::Small)
                .color(Role::TextDim)
                .padding(4),
            label(display)
                .status()
                .align(Align::End)
                .size(TextSize::Display)
                .color(Role::TextBright)
                .padding(4),
            grid(4, keys).spacing(4),
        ])
        .spacing(4)
        .padding(8)
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        if event.modifiers.contains(Modifiers::CONTROL) || event.modifiers.contains(Modifiers::ALT)
        {
            return None;
        }
        match event.key {
            Key::Named(Named::Enter) => return Some(Msg::Equals),
            Key::Named(Named::Escape) => return Some(Msg::Clear),
            Key::Named(Named::Delete) => return Some(Msg::ClearEntry),
            Key::Named(Named::Backspace) => return Some(Msg::Backspace),
            _ => {}
        }
        Some(match event.text? {
            d @ '0'..='9' => Msg::Digit(d as u8 - b'0'),
            // Either separator, whatever the language: the keypad's
            // decimal key types `,` on a Swedish keyboard.
            '.' | ',' => Msg::Point,
            '+' => Msg::Op(Op::Add),
            '-' => Msg::Op(Op::Subtract),
            '*' => Msg::Op(Op::Multiply),
            '/' => Msg::Op(Op::Divide),
            '=' => Msg::Equals,
            '%' => Msg::Percent,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[Msg]) -> Result<String, Fault> {
        let mut calculator = Calculator::default();
        for &key in keys {
            calculator.press(key);
        }
        calculator.display()
    }

    use Msg::*;
    const fn n(d: u8) -> Msg {
        Digit(d)
    }

    #[test]
    fn seven_plus_five() {
        assert_eq!(
            run(&[n(7), Op(super::Op::Add), n(5), Equals]).unwrap(),
            "12"
        );
    }

    #[test]
    fn left_to_right_and_repeated_equals() {
        let (add, mul) = (Op(super::Op::Add), Op(super::Op::Multiply));
        assert_eq!(run(&[n(2), add, n(3), mul, n(4), Equals]).unwrap(), "20");
        assert_eq!(run(&[n(2), add, n(3), Equals, Equals]).unwrap(), "8");
        // An operation pressed twice: the newer one counts.
        assert_eq!(run(&[n(9), add, mul, n(2), Equals]).unwrap(), "18");
        // `5 × =` squares, as on a desk calculator.
        assert_eq!(run(&[n(5), mul, Equals]).unwrap(), "25");
    }

    #[test]
    fn decimals_typing_and_editing() {
        let add = Op(super::Op::Add);
        assert_eq!(
            run(&[Point, n(1), add, Point, n(2), Equals]).unwrap(),
            "0.3"
        );
        assert_eq!(run(&[n(1), Point]).unwrap(), "1.");
        assert_eq!(run(&[n(1), Point, Point, n(5)]).unwrap(), "1.5");
        assert_eq!(run(&[n(0), n(0), n(7)]).unwrap(), "7");
        assert_eq!(
            run(&[n(1), n(2), Backspace, Backspace, Backspace]).unwrap(),
            "0"
        );
        assert_eq!(run(&[n(3), Negate]).unwrap(), "-3");
        assert_eq!(run(&[n(3), Negate, Negate]).unwrap(), "3");
        assert_eq!(
            run(&[n(4), add, n(9), ClearEntry, n(1), Equals]).unwrap(),
            "5"
        );
        assert_eq!(run(&[n(4), add, n(9), Clear]).unwrap(), "0");
    }

    #[test]
    fn percent_of_the_first_number() {
        let (add, mul) = (Op(super::Op::Add), Op(super::Op::Multiply));
        assert_eq!(
            run(&[n(2), n(0), n(0), add, n(1), n(0), Percent, Equals]).unwrap(),
            "220"
        );
        assert_eq!(
            run(&[n(5), n(0), mul, n(1), n(0), Percent, Equals]).unwrap(),
            "5"
        );
        assert_eq!(run(&[n(7), Percent]).unwrap(), "0.07");
    }

    #[test]
    fn faults_and_recovery() {
        let div = Op(super::Op::Divide);
        assert_eq!(run(&[n(1), div, n(0), Equals]), Err(Fault::DivideByZero));
        // Operations are ignored until a number or a clear.
        assert_eq!(
            run(&[n(1), div, n(0), Equals, Negate]),
            Err(Fault::DivideByZero)
        );
        assert_eq!(run(&[n(1), div, n(0), Equals, n(4)]).unwrap(), "4");
        let mut nines = vec![n(9); 20];
        assert_eq!(
            run(&nines).unwrap(),
            "9999999999999999",
            "16 digits at most"
        );
        nines.extend([Op(super::Op::Multiply), Equals]);
        assert_eq!(run(&nines), Err(Fault::Overflow));
    }
}

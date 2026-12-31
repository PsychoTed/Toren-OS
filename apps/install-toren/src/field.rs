// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the person types, one line for each question. A field is drawn as a button: a press, or Enter on it, makes it the one
//! that is typed in.

use crate::setup::Msg;
use alloc::string::String;
use toren_gui::app::{Align, Element, Text, button};
use zeroize::Zeroizing;

/// The words of the recovery key that are typed back.
pub const WORDS: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    City,
    /// How much of the space Toren gets.
    Size,
    /// Of a partition.
    Name,
    /// Of a partition.
    Part,
    Password,
    Again,
    Code,
    /// The password of a Wi-Fi network.
    Wifi,
    Word(usize),
}

const COUNT: usize = 8 + WORDS;

impl Field {
    fn place(self) -> usize {
        match self {
            Field::City => 0,
            Field::Size => 1,
            Field::Name => 2,
            Field::Part => 3,
            Field::Password => 4,
            Field::Again => 5,
            Field::Code => 6,
            Field::Wifi => 7,
            Field::Word(at) => 8 + at.min(WORDS - 1),
        }
    }

    /// The most letters.
    fn longest(self) -> usize {
        match self {
            // 4 bytes each at most, and 255 bytes in all.
            Field::Password | Field::Again => 63,
            Field::Wifi => crate::wifi::PASSWORD_MAX,
            Field::Size | Field::Part => 6,
            Field::Name => fat_format::NAME_MAX,
            Field::Word(_) => 8,
            Field::City | Field::Code => 40,
        }
    }

    fn takes(self, letter: char) -> bool {
        match self {
            Field::Size | Field::Part => letter.is_ascii_digit(),
            Field::Word(_) => letter.is_alphabetic(),
            Field::Wifi => matches!(letter, ' '..='~'),
            _ => !letter.is_control(),
        }
    }
}

/// With room for the longest from the start, so that a password never moves and leaves a copy behind.
pub struct Fields([Zeroizing<String>; COUNT]);

impl Fields {
    pub fn new() -> Self {
        Self(core::array::from_fn(|_| {
            Zeroizing::new(String::with_capacity(256))
        }))
    }

    pub fn get(&self, field: Field) -> &str {
        &self.0[field.place()]
    }

    pub fn set(&mut self, field: Field, text: &str) {
        self.clear(field);
        self.0[field.place()].push_str(text);
    }

    pub fn clear(&mut self, field: Field) {
        // Written over, and still with its room.
        let mut empty = Zeroizing::new(String::with_capacity(256));
        core::mem::swap(&mut self.0[field.place()], &mut empty);
    }

    /// Whether something changed.
    pub fn push(&mut self, field: Field, letter: char) -> bool {
        let text = &mut self.0[field.place()];
        let fits = field.takes(letter) && text.chars().count() < field.longest();
        if fits {
            text.push(letter);
        }
        fits
    }

    pub fn pop(&mut self, field: Field) -> bool {
        self.0[field.place()].pop().is_some()
    }
}

/// The field, whose `question` has a place for the text. `typed` is the one that is typed in now.
pub fn field<'a>(
    fields: &Fields,
    field: Field,
    typed: Option<Field>,
    question: Text,
) -> Element<'a, Msg> {
    let text = fields.get(field);
    let mut shown = match field {
        Field::Password | Field::Again | Field::Wifi => "•".repeat(text.chars().count()),
        _ => String::from(text),
    };
    let is_typed = typed == Some(field);
    if is_typed {
        shown.push('|');
    }
    button(question.with("text", shown))
        .align(Align::Start)
        .truncate()
        .selected(is_typed)
        .on_press(Msg::Field(field))
}

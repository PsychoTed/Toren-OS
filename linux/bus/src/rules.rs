// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which signals a program wants: "Match Rules" in the D-Bus specification.

use crate::wire::{CALL, ERROR, Header, RETURN, SIGNAL};
use alloc::string::String;
use alloc::vec::Vec;

/// The number of the last argument that a rule can name.
const LAST_ARGUMENT: usize = 63;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum How {
    /// The same text.
    Same,
    /// The same, or one is a folder of the other and ends in `/`.
    Path,
    /// The same name, or one below it.
    Namespace,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Rule {
    kind: Option<u8>,
    /// A name on the bus.
    pub sender: Option<String>,
    interface: Option<String>,
    member: Option<String>,
    path: Option<String>,
    path_namespace: Option<String>,
    destination: Option<String>,
    arguments: Vec<(usize, How, String)>,
}

impl Rule {
    pub fn read(text: &str) -> Option<Rule> {
        let mut rule = Rule::default();
        let mut rest = text.trim();
        while !rest.is_empty() {
            let (key, after) = rest.split_once('=')?;
            let (value, after) = value(after)?;
            rest = after.trim_start();
            let place = match key.trim() {
                "type" => {
                    let kind = match value.as_str() {
                        "signal" => SIGNAL,
                        "method_call" => CALL,
                        "method_return" => RETURN,
                        "error" => ERROR,
                        _ => return None,
                    };
                    if rule.kind.replace(kind).is_some() {
                        return None;
                    }
                    continue;
                }
                // Nobody here hears what is for others.
                "eavesdrop" => {
                    matches!(value.as_str(), "true" | "false").then_some(())?;
                    continue;
                }
                "sender" => &mut rule.sender,
                "interface" => &mut rule.interface,
                "member" => &mut rule.member,
                "path" => &mut rule.path,
                "path_namespace" => &mut rule.path_namespace,
                "destination" => &mut rule.destination,
                key => {
                    let (number, how) = argument(key)?;
                    rule.arguments.push((number, how, value));
                    continue;
                }
            };
            if place.replace(value).is_some() {
                return None;
            }
        }
        (rule.path.is_none() || rule.path_namespace.is_none()).then_some(rule)
    }

    /// Whether a message is one of these, apart from who sent it.
    pub fn fits(&self, header: &Header, body: &[u8]) -> bool {
        let same = |wanted: &Option<String>, is: &Option<String>| {
            wanted.is_none() || wanted.as_deref() == is.as_deref()
        };
        let path = header.path.as_deref().unwrap_or_default();
        let is_below = |above: &str| above == "/" || is_same_or_below(path, above, '/');
        self.kind.is_none_or(|kind| kind == header.kind)
            && same(&self.interface, &header.interface)
            && same(&self.member, &header.member)
            && same(&self.path, &header.path)
            && same(&self.destination, &header.destination)
            && self.path_namespace.as_deref().is_none_or(is_below)
            && self.arguments.iter().all(|(number, how, wanted)| {
                let mut arguments = header.arguments(body);
                let found = arguments.find(|(at, _, _)| at == number);
                found.is_some_and(|(_, is_path, text)| match how {
                    How::Same => !is_path && text == wanted,
                    How::Path => {
                        text == wanted
                            || (wanted.ends_with('/') && text.starts_with(wanted.as_str()))
                            || (text.ends_with('/') && wanted.starts_with(text))
                    }
                    How::Namespace => !is_path && is_same_or_below(text, wanted, '.'),
                })
            })
    }
}

fn is_same_or_below(text: &str, above: &str, between: char) -> bool {
    let rest = text.strip_prefix(above);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(between))
}

/// `arg0`, `arg5path` or `arg0namespace`.
fn argument(key: &str) -> Option<(usize, How)> {
    let rest = key.strip_prefix("arg")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit());
    let (number, how) = rest.split_at(digits.unwrap_or(rest.len()));
    let number = number.parse().ok().filter(|n| *n <= LAST_ARGUMENT)?;
    let how = match how {
        "" => How::Same,
        "path" => How::Path,
        "namespace" if number == 0 => How::Namespace,
        _ => return None,
    };
    Some((number, how))
}

/// The value at the start of `text`, and what comes after the comma. Quotes are as in a shell: nothing is special
/// between two `'`, and outside them `\'` is a quote.
fn value(text: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' => quoted = !quoted,
            ',' if !quoted => return Some((value, text.get(at..)?.strip_prefix(',')?)),
            '\\' if !quoted && chars.peek().is_some_and(|(_, c)| *c == '\'') => {
                chars.next();
                value.push('\'');
            }
            c => value.push(c),
        }
    }
    (!quoted).then_some((value, ""))
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Fluent subset reader. Line based: an entry starts at column zero and
//! runs over every following indented (or blank) line.

use crate::Element;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Why a `.ftl` file was rejected, and on which line (1-based).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub kind: ErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Not `identifier = value`, or an indented line with no entry.
    Entry,
    /// A message ID used twice.
    Duplicate,
    /// A `{` without its `}`, or a stray `}`.
    Brace,
    /// Fluent syntax outside the supported subset.
    Unsupported,
    /// A selection without exactly one `*[default]` variant.
    Default,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {:?}", self.line, self.kind)
    }
}

fn error(line: usize, kind: ErrorKind) -> ParseError {
    ParseError { line, kind }
}

fn is_identifier(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Every message in a file: (ID, pattern).
pub(crate) fn entries(source: &str) -> Result<Vec<(String, Vec<Element>)>, ParseError> {
    let mut out = Vec::new();
    // (ID, first line number, lines of the value)
    let mut current: Option<(String, usize, Vec<&str>)> = None;
    let finish = |current: Option<(String, usize, Vec<&str>)>,
                  out: &mut Vec<(String, Vec<Element>)>|
     -> Result<(), ParseError> {
        if let Some((id, line, mut lines)) = current {
            while lines.last().is_some_and(|l| l.is_empty()) {
                lines.pop();
            }
            if out.iter().any(|(existing, _)| *existing == id) {
                return Err(error(line, ErrorKind::Duplicate));
            }
            let pattern = pattern(&lines, line)?;
            if pattern.is_empty() {
                return Err(error(line, ErrorKind::Entry));
            }
            out.push((id, pattern));
        }
        Ok(())
    };
    for (index, raw) in source.lines().enumerate() {
        let number = index + 1;
        let line = raw.trim_end();
        if line.is_empty() {
            if let Some((_, _, lines)) = &mut current {
                lines.push("");
            }
            continue;
        }
        // A selection's closing brace may sit at column zero, as Fluent's
        // own examples write it.
        if line.starts_with(' ') || (line.starts_with('}') && current.is_some()) {
            let Some((_, _, lines)) = &mut current else {
                return Err(error(number, ErrorKind::Entry));
            };
            let text = line.trim_start();
            if text.starts_with('.') {
                // Attributes (`.placeholder = ...`) are not in the subset.
                return Err(error(number, ErrorKind::Unsupported));
            }
            lines.push(text);
            continue;
        }
        finish(current.take(), &mut out)?;
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with('-') {
            // Terms (`-brand = Toren`).
            return Err(error(number, ErrorKind::Unsupported));
        }
        let (id, value) = line
            .split_once('=')
            .ok_or(error(number, ErrorKind::Entry))?;
        let id = id.trim_end();
        if !is_identifier(id) {
            return Err(error(number, ErrorKind::Entry));
        }
        let value = value.trim_start();
        let mut lines = Vec::new();
        if !value.is_empty() {
            lines.push(value);
        }
        current = Some((id.to_string(), number, lines));
    }
    finish(current, &mut out)?;
    Ok(out)
}

/// Parse the lines of one value, `first` being the entry's line number.
fn pattern(lines: &[&str], first: usize) -> Result<Vec<Element>, ParseError> {
    let joined = lines.join("\n");
    elements(&joined, first, true)
}

fn push_text(out: &mut Vec<Element>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Element::Text(previous)) = out.last_mut() {
        previous.push_str(text);
    } else {
        out.push(Element::Text(text.to_string()));
    }
}

/// Text with `{ ... }` placeables. `allow_select` is false inside a
/// variant: nested selections are outside the subset.
fn elements(text: &str, first: usize, allow_select: bool) -> Result<Vec<Element>, ParseError> {
    let mut out = Vec::new();
    let mut rest = text;
    let line_of = |rest: &str| first + text[..text.len() - rest.len()].matches('\n').count();
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err(error(line_of(&rest[open..]), ErrorKind::Brace));
        }
        push_text(&mut out, &rest[..open]);
        let at = line_of(&rest[open..]);
        let close = matching(&rest[open..]).ok_or(error(at, ErrorKind::Brace))?;
        let inner = rest[open + 1..open + close].trim();
        out.push(placeable(inner, at, allow_select)?);
        rest = &rest[open + close + 1..];
    }
    push_text(&mut out, rest);
    Ok(out)
}

/// The offset of the `}` matching the `{` at offset zero.
fn matching(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn variable(text: &str, line: usize) -> Result<String, ParseError> {
    let name = text
        .strip_prefix('$')
        .ok_or(error(line, ErrorKind::Unsupported))?;
    if is_identifier(name) {
        Ok(name.to_string())
    } else {
        Err(error(line, ErrorKind::Unsupported))
    }
}

fn placeable(inner: &str, line: usize, allow_select: bool) -> Result<Element, ParseError> {
    let Some((selector, body)) = inner.split_once("->") else {
        return Ok(Element::Var(variable(inner, line)?));
    };
    if !allow_select {
        return Err(error(line, ErrorKind::Unsupported));
    }
    let var = variable(selector.trim(), line)?;
    if let Some(nested) = body.find("->") {
        // A selection inside a variant: outside the subset.
        let at = line + body[..nested].matches('\n').count();
        return Err(error(at, ErrorKind::Unsupported));
    }
    let mut variants: Vec<(String, Vec<Element>)> = Vec::new();
    let mut default = None;
    // (key, is default, first line, value lines)
    let mut current: Option<(String, bool, usize, Vec<&str>)> = None;
    let mut finish = |current: Option<(String, bool, usize, Vec<&str>)>,
                      variants: &mut Vec<(String, Vec<Element>)>|
     -> Result<(), ParseError> {
        if let Some((key, is_default, at, lines)) = current {
            if is_default {
                if default.is_some() {
                    return Err(error(at, ErrorKind::Default));
                }
                default = Some(variants.len());
            }
            let value = lines.join("\n");
            variants.push((key, elements(value.trim(), at, false)?));
        }
        Ok(())
    };
    for (offset, raw) in body.split('\n').enumerate() {
        let at = line + offset;
        let text = raw.trim();
        if text.is_empty() {
            continue;
        }
        let (is_default, keyed) = match text.strip_prefix('*') {
            Some(keyed) => (true, keyed),
            None => (false, text),
        };
        if let Some(keyed) = keyed.strip_prefix('[') {
            finish(current.take(), &mut variants)?;
            let (key, value) = keyed.split_once(']').ok_or(error(at, ErrorKind::Entry))?;
            let key = key.trim();
            if key.is_empty() || key.contains(char::is_whitespace) {
                return Err(error(at, ErrorKind::Entry));
            }
            let mut lines = Vec::new();
            let value = value.trim();
            if !value.is_empty() {
                lines.push(value);
            }
            current = Some((key.to_string(), is_default, at, lines));
        } else if let Some((_, _, _, lines)) = &mut current {
            lines.push(text);
        } else {
            return Err(error(at, ErrorKind::Entry));
        }
    }
    finish(current, &mut variants)?;
    let default = default.ok_or(error(line, ErrorKind::Default))?;
    Ok(Element::Select {
        var,
        variants,
        default,
    })
}

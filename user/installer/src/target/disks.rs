// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of the computer's disks (docs/INSTALLER.md, "Several disks"). The kernel gives one endpoint for
//! each. With a single one there is nothing to choose, and no number anywhere.
//!
//! The number is said each time, also with the code, so that the code alone never decides which disk
//! is written. It stays the same until the computer is restarted.

use super::*;
use crate::blockproto::UPDATE_NONE;
use core::fmt;
use core::sync::atomic::{AtomicU32, Ordering};

/// The endpoints' names in the startup block (`INSTALL_CAPS` in kernel/src/fs.rs).
const NAMES: [&str; 16] = [
    "block", "block2", "block3", "block4", "block5", "block6", "block7", "block8", "block9",
    "block10", "block11", "block12", "block13", "block14", "block15", "block16",
];
/// The endpoints (0: none, and none after it). Set by the first thread before the working thread exists.
static BLOCKS: [AtomicU32; NAMES.len()] = [const { AtomicU32::new(0) }; NAMES.len()];
/// The number of the disk that is spoken of. 0: there is only one.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// Take the disks from the startup block. `false`: there are none.
pub fn take(start: &Startup<'_>) -> bool {
    for (block, name) in BLOCKS.iter().zip(NAMES) {
        let Some(handle) = start.capability(name) else {
            break;
        };
        block.store(handle.raw(), Ordering::Release);
    }
    blocks().next().is_some()
}

fn blocks() -> impl Iterator<Item = Handle> {
    let raw = BLOCKS.iter().map(|block| block.load(Ordering::Acquire));
    raw.take_while(|&raw| raw != 0)
        .filter_map(|raw| Handle::from_raw(raw).ok())
}

/// The disk with this number, from 0.
pub fn nth(at: usize) -> Option<Handle> {
    blocks().nth(at)
}

pub fn count() -> usize {
    blocks().count()
}

pub fn several() -> bool {
    NUMBER.load(Ordering::Acquire) != 0
}

/// "Disk", or "Disk 2" when there are several.
pub struct Heading;

impl fmt::Display for Heading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match NUMBER.load(Ordering::Acquire) {
            0 => f.write_str("Disk"),
            number => write!(f, "Disk {number}"),
        }
    }
}

/// What to type after `install` or `update`, with this code.
pub struct Command<'a>(pub &'a str);

impl fmt::Display for Command<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match NUMBER.load(Ordering::Acquire) {
            0 => f.write_str(self.0),
            number => write!(f, "{number} {}", self.0),
        }
    }
}

/// The disk that `typed` is about, and the rest of what was typed. `Err`: the exit code, when the disks were
/// listed or it is not clear which one is meant.
pub fn choose(typed: &str, update: bool) -> Result<(Handle, &str), u32> {
    let command = if update { "update" } else { "install" };
    let (word, rest) = typed.split_once(' ').unwrap_or((typed, ""));
    let count = blocks().count();
    if count == 1 {
        // Its number is not asked for, but it is no mistake either.
        let typed = if word == "1" { rest.trim() } else { typed };
        return blocks().next().map(|block| (block, typed)).ok_or(1);
    }
    // A code has four characters.
    let number = Some(word).filter(|word| word.len() < 4);
    let number = number.and_then(|word| word.parse::<usize>().ok());
    if let Some(number) = number {
        let block = number.checked_sub(1).and_then(|at| blocks().nth(at));
        let Some(block) = block else {
            say!("installer: there is no disk {number}: nothing was written\n");
            return Err(2);
        };
        NUMBER.store(number as u32, Ordering::Release);
        return Ok((block, rest.trim()));
    }
    // For an update most disks are out of the question.
    let mut fitting = (1..).zip(blocks()).filter(|&(_, block)| {
        !update || describe(block, false).is_ok_and(|disk| disk.update != UPDATE_NONE)
    });
    if let (Some((number, block)), None, true) = (fitting.next(), fitting.next(), update) {
        NUMBER.store(number, Ordering::Release);
        return Ok((block, typed));
    }
    if !typed.is_empty() {
        say!(
            "installer: this computer has {count} disks. Say which one, with its number before the \
             code; `{command}` shows them. Nothing was written.\n"
        );
        return Err(2);
    }
    for (number, block) in (1..).zip(blocks()) {
        NUMBER.store(number, Ordering::Release);
        if let Err(code) = describe(block, true) {
            say!("{Heading}: the disk driver does not answer (error {code})\n");
        }
        say!("\n");
    }
    say!(
        "This computer has {count} disks. Nothing has been written. Choose one with its number, for \
         example:\n    {command} {count}\n"
    );
    Err(0)
}

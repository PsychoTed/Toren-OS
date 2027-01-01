// SPDX-License-Identifier: MIT OR Apache-2.0
//! For `apps/check-disks.py` (feature `test-guard`, never in what is released): what this program must not be able to do, however
//! wrong it is itself. It asks the partition servers without the key, with another disk's key, and with the right key for
//! what Toren runs from. The test then looks at the disks, of which not one byte may have changed. It can also end in the
//! middle of a change.

use crate::block::call;
use crate::blockproto::{
    CREATE, DATA_BASIC, DATA_SWAP, DELETE, EMPTY, ERR_BUSY, ERR_DENIED, ERR_MALFORMED,
    ERR_NO_VOLUME, MEND, OPEN, PART_DATA,
};
use crate::disk_changes::{Disk, Entry, Way, describe, entries, free};
use crate::gpt;
use alloc::format;
use alloc::vec::Vec;
use libtoren::{Endpoint, Handle, OwnedHandle, debug_write, flags, rights};
use toren_setup::{Change, Order};

struct Tally {
    refused: u32,
    wrong: u32,
}

impl Tally {
    /// `op` with a copy of `key`, which must be refused with `why`.
    fn refuses(&mut self, block: Handle, key: Option<Handle>, op: u32, payload: &[u8], why: u32) {
        let lent = key.map(|key| key.derive(rights::SEND, flags::TRANSFERABLE));
        let Ok(lent) = lent.transpose() else {
            self.wrong += 1;
            return;
        };
        let lent: Option<OwnedHandle> = lent;
        let lent = lent.as_ref().map(OwnedHandle::handle);
        let answer = call(&Endpoint(block), op, payload, lent, &mut [0u8; 20]);
        if answer == Err(why) {
            self.refused += 1;
        } else {
            self.wrong += 1;
            let _ = debug_write(&format!(
                "disk-manager: guard: FAIL {op} gave {answer:?}, not {why}\n"
            ));
        }
    }
}

/// For a partition in `area`, with the table's checksum. `purpose`: `DATA_*`.
fn create(crc: u32, area: (u64, u64), purpose: u32) -> [u8; 24] {
    let mut payload = [0u8; 24];
    payload[..4].copy_from_slice(&crc.to_le_bytes());
    payload[4..12].copy_from_slice(&area.0.to_le_bytes());
    payload[12..20].copy_from_slice(&area.1.to_le_bytes());
    payload[20..].copy_from_slice(&purpose.to_le_bytes());
    payload
}

fn pair(crc: u32, number: u32) -> [u8; 8] {
    let mut payload = [0u8; 8];
    payload[..4].copy_from_slice(&crc.to_le_bytes());
    payload[4..].copy_from_slice(&number.to_le_bytes());
    payload
}

/// Ends the program between the changes of an order that formats a partition with the name `die`.
pub fn die(order: &Order, percent: u8) {
    let named = |change: &Change| matches!(change, Change::Format { name, .. } if name == "die");
    if percent > 0 && order.changes.iter().any(named) {
        let _ = debug_write("disk-manager: guard: ends in the middle\n");
        libtoren::exit(9);
    }
}

/// Everything that must be refused on every disk. `when`: for the line that says how it went.
pub fn check(ways: &[Way], when: &str) {
    let mut tally = Tally {
        refused: 0,
        wrong: 0,
    };
    for (at, way) in ways.iter().enumerate() {
        let Ok((disk, _)) = describe(way.block) else {
            tally.wrong += 1;
            continue;
        };
        one(&mut tally, ways, at, way, &disk);
    }
    let _ = debug_write(&format!(
        "disk-manager: guard {when}: {} disks, {} refused, {} wrong\n",
        ways.len(),
        tally.refused,
        tally.wrong
    ));
}

fn one(tally: &mut Tally, ways: &[Way], at: usize, way: &Way, disk: &Disk) {
    let parts = entries(way.block, usize::MAX).unwrap_or_default();
    let (crc, space) = free(way.block, 0).unwrap_or((0, None));
    let sectors = disk.sectors.to_le_bytes();
    let first = parts.iter().find(|part| !part.runs);
    // Without a key, and with each of the other disks'.
    let others = ways.iter().enumerate().filter(|(other, _)| *other != at);
    let keys: Vec<(Option<Handle>, u32)> = core::iter::once((None, ERR_MALFORMED))
        .chain(others.map(|(_, other)| (other.key, ERR_DENIED)))
        .collect();
    for (key, why) in keys {
        tally.refuses(way.block, key, MEND, &[], why);
        if let Some(area) = space {
            let payload = create(crc, area, DATA_BASIC);
            tally.refuses(way.block, key, CREATE, &payload, why);
        }
        if let Some(part) = first {
            tally.refuses(way.block, key, DELETE, &pair(crc, part.number), why);
        }
        if !parts.iter().any(|part| part.runs) {
            tally.refuses(way.block, key, EMPTY, &sectors, why);
        }
    }
    // With its own key, but a swap partition where Toren does not run from, or a second one.
    let swaps = |part: &Entry| part.kind == gpt::TOREN_SWAP && !part.is_mbr;
    if let Some(area) = space
        && (parts.iter().any(swaps) || !parts.iter().any(|part| part.runs))
    {
        let payload = create(crc, area, DATA_SWAP);
        tally.refuses(way.block, way.key, CREATE, &payload, ERR_DENIED);
    }
    // With its own key, but Toren runs from it.
    for part in parts.iter().filter(|part| part.runs) {
        let number = part.number;
        tally.refuses(way.block, way.key, DELETE, &pair(crc, number), ERR_BUSY);
        tally.refuses(way.block, way.key, EMPTY, &sectors, ERR_BUSY);
        // To write in it. It has none of the kinds that a partition for files has.
        let mut open = [0u8; 12];
        open[..4].copy_from_slice(&PART_DATA.to_le_bytes());
        open[4..8].copy_from_slice(&number.to_le_bytes());
        open[8..].copy_from_slice(&crc.to_le_bytes());
        tally.refuses(way.block, way.key, OPEN, &open, ERR_NO_VOLUME);
    }
}

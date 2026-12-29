// SPDX-License-Identifier: MIT OR Apache-2.0
//! Avkodarna för etikett, överblock och blockpekare får aldrig få panik, och allt de godtar
//! måste koda tillbaka till exakt samma byte (kanonisk kodning, TFS_FORMAT.md). Checksumman
//! räknas om innan avkodningen, annars skulle nästan inga indata komma förbi den.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tfs::format::*;

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    match sel % 3 {
        0 => {
            let Ok(raw) = <[u8; BLKPTR_SIZE]>::try_from(rest) else {
                return;
            };
            if let Ok(ptr) = BlockPtr::decode(&raw) {
                assert_eq!(
                    BlockPtr::encode(ptr.as_ref()),
                    raw,
                    "blockpekaren inte kanonisk"
                );
                if let Some(p) = ptr {
                    assert_eq!(p.validate(), Ok(()));
                }
            }
        }
        1 => {
            let Some(mut b) = with_checksum(rest) else {
                return;
            };
            let slot = u32::from(sel >> 2) % RING_SLOTS;
            if let Ok(SlotContent::Valid(ub)) = Uberblock::decode(&b, slot) {
                assert_eq!(Uberblock::slot_for(ub.txg), slot);
                // What a feature bit allows at the end is ignored, and not written back.
                if ub.features.uses_superblock_end() {
                    b[248..CHECKSUM_OFFSET].fill(0);
                    let sum = sha384(&b[..CHECKSUM_OFFSET]);
                    b[CHECKSUM_OFFSET..].copy_from_slice(&sum);
                }
                assert_eq!(
                    ub.encode().expect("godtaget måste gå att koda"),
                    b,
                    "överblocket inte kanoniskt"
                );
            }
        }
        _ => {
            let Some(b) = with_checksum(rest) else { return };
            let copy = if sel & 4 == 0 {
                LabelCopy::A
            } else {
                LabelCopy::B
            };
            if let Ok(label) = Label::decode(&b, copy) {
                assert_eq!(label.encode(copy), b, "etiketten inte kanonisk");
            }
        }
    }
});

/// Ett block av indata (utfyllt med nollor) med giltig checksumma.
fn with_checksum(data: &[u8]) -> Option<Block> {
    if data.len() > CHECKSUM_OFFSET {
        return None;
    }
    let mut b = [0u8; BLOCK_SIZE];
    b[..data.len()].copy_from_slice(data);
    let sum = sha384(&b[..CHECKSUM_OFFSET]);
    b[CHECKSUM_OFFSET..].copy_from_slice(&sum);
    Some(b)
}

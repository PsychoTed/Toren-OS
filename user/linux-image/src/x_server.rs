// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the shell hands an app the two programs that are its own X server (ADR-0077): in one memory object, after a head that says
//! where each begins and how long it is.

/// The boot modules (`tools/x11`).
pub const NAMES: [&str; 2] = ["xwayland", "xwayland-satellite"];
/// Bytes before the first program.
pub const HEAD: u64 = 32;

/// `parts`: for each program where it begins, and its length.
pub fn head(parts: [[u64; 2]; 2]) -> [u8; HEAD as usize] {
    let mut head = [0; HEAD as usize];
    for (room, number) in head.as_chunks_mut().0.iter_mut().zip(parts.as_flattened()) {
        *room = number.to_le_bytes();
    }
    head
}

/// The two programs in what [`head`] begins.
pub fn programs(object: &[u8]) -> Option<[&[u8]; 2]> {
    let (head, _) = object.split_at_checked(HEAD as usize)?;
    let [at, len, next_at, next_len] = head.as_chunks().0 else {
        return None;
    };
    let part = |at: &[u8; 8], len: &[u8; 8]| {
        let [at, len] = [at, len].map(|n| usize::try_from(u64::from_le_bytes(*n)));
        object.get(at.ok()?..)?.get(..len.ok()?)
    };
    Some([part(at, len)?, part(next_at, next_len)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_put_in_comes_out() {
        let mut object = head([[32, 3], [35, 2]]).to_vec();
        object.extend(b"oneTW\0\0");
        assert_eq!(programs(&object), Some([&b"one"[..], b"TW"]));
        for parts in [
            [[32, 3], [35, 6]],
            [[41, 0], [32, 1]],
            [[u64::MAX, 2], [32, 1]],
            [[32, u64::MAX], [32, 1]],
        ] {
            object[..32].copy_from_slice(&head(parts));
            assert_eq!(programs(&object), None);
        }
        assert_eq!(programs(&object[..31]), None);
    }
}

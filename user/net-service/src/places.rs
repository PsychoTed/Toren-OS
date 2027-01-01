// SPDX-License-Identifier: MIT OR Apache-2.0
//! Lists whose places keep their number. They are only as long as they have needed to be, because every packet makes
//! this program look through all of them (DOS-365).

use alloc::vec::Vec;

/// The number of a free place, a new one if there is none, or `None` when all `most` are taken.
pub fn free_place<T>(places: &mut Vec<Option<T>>, most: usize) -> Option<usize> {
    if let Some(free) = places.iter().position(Option::is_none) {
        return Some(free);
    }
    (places.len() < most).then(|| {
        places.push(None);
        places.len() - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_grows_only_when_it_is_full() {
        let mut places = Vec::new();
        for number in 0..3 {
            assert_eq!(free_place(&mut places, 3), Some(number));
            // Asked for and not used.
            assert_eq!(free_place(&mut places, 3), Some(number));
            places[number] = Some(());
        }
        assert_eq!(free_place(&mut places, 3), None);
        places[1] = None;
        assert_eq!(free_place(&mut places, 3), Some(1));
        assert_eq!(places.len(), 3);
    }
}

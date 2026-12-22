// SPDX-License-Identifier: MIT OR Apache-2.0
//! The guest's memory, as the devices see it.

/// Accesses outside the guest's memory answer `false`. The guest runs at the same time and can change
/// everything: read each value once, then check it.
pub trait Memory {
    fn size(&self) -> u64;
    fn read(&self, address: u64, data: &mut [u8]) -> bool;
    fn write(&mut self, address: u64, data: &[u8]) -> bool;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Ram(pub(crate) Vec<u8>);

    impl Ram {
        fn range(&self, address: u64, length: usize) -> Option<std::ops::Range<usize>> {
            let start = usize::try_from(address).ok()?;
            let end = start.checked_add(length)?;
            (end <= self.0.len()).then_some(start..end)
        }
    }

    impl Memory for Ram {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read(&self, address: u64, data: &mut [u8]) -> bool {
            self.range(address, data.len())
                .map(|range| data.copy_from_slice(&self.0[range]))
                .is_some()
        }
        fn write(&mut self, address: u64, data: &[u8]) -> bool {
            self.range(address, data.len())
                .map(|range| self.0[range].copy_from_slice(data))
                .is_some()
        }
    }
}

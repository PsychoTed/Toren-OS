// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::Rejection;

// Keep space for non-buffer handles, including the screen and at least the
// four free receive slots required by ipc_recv.
#[cfg(not(all(target_os = "none", feature = "test-budget")))]
const RESERVED_CAPABILITIES: usize = 32;
#[cfg(not(all(target_os = "none", feature = "test-budget")))]
const TOTAL: usize = libtoren::CAPABILITY_SLOTS - RESERVED_CAPABILITIES;
#[cfg(all(target_os = "none", feature = "test-budget"))]
const TOTAL: usize = 3;
const PER_CLIENT: usize = 2;
pub const IDLE_NS: u64 = 2_000_000_000;

struct Entry<T> {
    client: u64,
    buffer: u64,
    last_used: u64,
    value: T,
}

pub struct Buffers<T> {
    entries: [Option<Entry<T>>; TOTAL],
}

impl<T> Buffers<T> {
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; TOTAL],
        }
    }

    pub fn insert(
        &mut self,
        client: u64,
        buffer: u64,
        now: u64,
        value: T,
    ) -> Result<(), Rejection> {
        let slot = &mut self.entries[self.available_slot(client, buffer, now)?];
        *slot = Some(Entry {
            client,
            buffer,
            last_used: now,
            value,
        });
        Ok(())
    }

    pub fn check_capacity(&self, client: u64, buffer: u64, now: u64) -> Result<(), Rejection> {
        self.available_slot(client, buffer, now).map(|_| ())
    }

    fn available_slot(&self, client: u64, buffer: u64, now: u64) -> Result<usize, Rejection> {
        if self.index(client, buffer).is_some() {
            return Err(Rejection::Malformed);
        }
        let client_full = self
            .entries
            .iter()
            .flatten()
            .filter(|entry| entry.client == client)
            .count()
            >= PER_CLIENT;
        if !client_full && let Some(slot) = self.entries.iter().position(Option::is_none) {
            return Ok(slot);
        }
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| Some((slot, entry.as_ref()?)))
            .filter(|(_, entry)| {
                (!client_full || entry.client == client)
                    && now.saturating_sub(entry.last_used) >= IDLE_NS
            })
            .min_by_key(|(_, entry)| entry.last_used)
            .map(|(slot, _)| slot)
            .ok_or(Rejection::BufferBudget)
    }

    pub fn get(&self, client: u64, buffer: u64) -> Option<&T> {
        self.entries[self.index(client, buffer)?]
            .as_ref()
            .map(|entry| &entry.value)
    }

    pub fn refresh(&mut self, client: u64, buffer: u64, now: u64) {
        if let Some(i) = self.index(client, buffer)
            && let Some(entry) = &mut self.entries[i]
        {
            entry.last_used = now;
        }
    }

    pub fn remove(&mut self, client: u64, buffer: u64) {
        if let Some(i) = self.index(client, buffer) {
            self.entries[i] = None;
        }
    }

    pub fn disconnect(&mut self, client: u64) {
        self.retain_client(client, |_| false);
    }

    pub fn retain_client(&mut self, client: u64, keep: impl Fn(&T) -> bool) {
        self.retain(|entry| entry.client != client || keep(&entry.value));
    }

    fn retain(&mut self, keep: impl Fn(&Entry<T>) -> bool) {
        for entry in &mut self.entries {
            if entry.as_ref().is_some_and(|entry| !keep(entry)) {
                *entry = None;
            }
        }
    }

    fn index(&self, client: u64, buffer: u64) -> Option<usize> {
        self.entries.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|entry| entry.client == client && entry.buffer == buffer)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Buffers, IDLE_NS, Rejection, TOTAL};

    #[test]
    fn idle_buffers_survive_without_pressure_and_keep_client_scope() {
        let mut buffers = Buffers::new();
        assert_eq!(buffers.insert(1, 1, 0, "first"), Ok(()));
        assert_eq!(buffers.insert(2, 1, IDLE_NS, "other client"), Ok(()));
        assert_eq!(buffers.get(1, 1), Some(&"first"));
        assert_eq!(buffers.get(2, 1), Some(&"other client"));
        buffers.disconnect(1);
        assert_eq!(buffers.get(1, 1), None);
        assert_eq!(buffers.get(2, 1), Some(&"other client"));
    }

    #[test]
    fn client_pressure_only_reclaims_that_clients_oldest_idle_buffer() {
        let mut buffers = Buffers::new();
        assert_eq!(buffers.insert(2, 1, 0, 20), Ok(()));
        assert_eq!(buffers.insert(1, 1, 0, 10), Ok(()));
        assert_eq!(buffers.insert(1, 2, 0, 11), Ok(()));
        buffers.refresh(1, 1, 1);
        assert_eq!(
            buffers.insert(1, 3, IDLE_NS - 1, 12),
            Err(Rejection::BufferBudget)
        );
        assert_eq!(buffers.check_capacity(1, 3, IDLE_NS), Ok(()));
        assert_eq!(buffers.get(1, 2), Some(&11));
        assert_eq!(buffers.insert(1, 3, IDLE_NS, 12), Ok(()));
        assert_eq!(buffers.get(1, 1), Some(&10));
        assert_eq!(buffers.get(1, 2), None);
        assert_eq!(buffers.get(2, 1), Some(&20));
        buffers.remove(1, 3);
        assert_eq!(buffers.insert(1, 2, IDLE_NS, 11), Ok(()));
    }

    #[test]
    fn global_pressure_reclaims_one_idle_buffer_even_below_client_limit() {
        let mut buffers = Buffers::new();
        for client in 1..=TOTAL as u64 {
            assert_eq!(buffers.insert(client, 1, 0, client), Ok(()));
        }
        buffers.refresh(1, 1, 1);
        assert_eq!(
            buffers.insert(0, 1, IDLE_NS - 1, 0),
            Err(Rejection::BufferBudget)
        );
        assert_eq!(buffers.insert(0, 1, IDLE_NS, 0), Ok(()));
        assert_eq!(buffers.get(1, 1), Some(&1));
        assert_eq!(buffers.get(2, 1), None);
        assert_eq!(buffers.get(3, 1), Some(&3));
        assert_eq!(buffers.get(0, 1), Some(&0));
    }
}

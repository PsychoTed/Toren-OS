// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::Rejection;

// Each registration is one fixed-size pixel object. Three slots bound the
// server as a whole; two per connection leave room for another client.
const TOTAL: usize = 3;
const PER_CLIENT: usize = 2;
pub const IDLE_NS: u64 = 2_000_000_000;

struct Entry<T> {
    client: u64,
    buffer: u64,
    expires: u64,
    value: T,
}

pub struct Buffers<T> {
    entries: [Option<Entry<T>>; TOTAL],
}

impl<T> Buffers<T> {
    pub fn new() -> Self {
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
        let slot = &mut self.entries[self.available_slot(client, buffer)?];
        *slot = Some(Entry {
            client,
            buffer,
            expires: now.saturating_add(IDLE_NS),
            value,
        });
        Ok(())
    }

    pub fn check_capacity(&self, client: u64, buffer: u64) -> Result<(), Rejection> {
        self.available_slot(client, buffer).map(|_| ())
    }

    fn available_slot(&self, client: u64, buffer: u64) -> Result<usize, Rejection> {
        if self.index(client, buffer).is_some() {
            return Err(Rejection::Malformed);
        }
        if self
            .entries
            .iter()
            .flatten()
            .filter(|entry| entry.client == client)
            .count()
            >= PER_CLIENT
        {
            return Err(Rejection::BufferBudget);
        }
        self.entries
            .iter()
            .position(Option::is_none)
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
            entry.expires = now.saturating_add(IDLE_NS);
        }
    }

    pub fn remove(&mut self, client: u64, buffer: u64) {
        if let Some(i) = self.index(client, buffer) {
            self.entries[i] = None;
        }
    }

    pub fn expire(&mut self, now: u64) {
        self.retain(|entry| entry.expires > now);
    }

    pub fn deadline(&self) -> Option<u64> {
        self.entries
            .iter()
            .flatten()
            .map(|entry| entry.expires)
            .min()
    }

    pub fn disconnect(&mut self, client: u64) {
        self.retain(|entry| entry.client != client);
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
    use super::{Buffers, IDLE_NS, Rejection};

    #[test]
    fn budgets_and_buffer_ids_are_isolated_across_clients() {
        let mut buffers = Buffers::new();
        assert_eq!(buffers.insert(1, 1, 0, "first"), Ok(()));
        assert_eq!(buffers.insert(1, 2, 0, "second"), Ok(()));
        assert_eq!(buffers.check_capacity(1, 3), Err(Rejection::BufferBudget));
        assert_eq!(buffers.insert(1, 3, 0, ""), Err(Rejection::BufferBudget));
        assert_eq!(buffers.get(2, 1), None);
        assert_eq!(buffers.insert(2, 1, 0, "other client"), Ok(()));
        assert_eq!(buffers.insert(2, 2, 0, ""), Err(Rejection::BufferBudget));
        assert_eq!(buffers.get(2, 1), Some(&"other client"));
        buffers.disconnect(1);
        assert_eq!(buffers.insert(2, 2, 0, ""), Ok(()));
        assert_eq!(buffers.get(1, 1), None);
    }

    #[test]
    fn removing_or_expiring_registrations_recovers_capacity() {
        let mut buffers = Buffers::new();
        assert_eq!(buffers.insert(1, 1, 0, 10), Ok(()));
        assert_eq!(buffers.insert(1, 1, 0, 11), Err(Rejection::Malformed));
        assert_eq!(buffers.insert(1, 2, 0, 20), Ok(()));
        buffers.refresh(1, 1, 1);
        assert_eq!(buffers.deadline(), Some(IDLE_NS));
        buffers.expire(IDLE_NS);
        assert_eq!(buffers.get(1, 1), Some(&10));
        assert_eq!(buffers.get(1, 2), None);
        buffers.remove(1, 1);
        assert_eq!(buffers.deadline(), None);
        assert_eq!(buffers.insert(1, 1, IDLE_NS, 11), Ok(()));
    }
}

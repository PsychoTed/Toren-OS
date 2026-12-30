// SPDX-License-Identifier: MIT OR Apache-2.0

//! The group's side of the graphics card ([`Cards`](crate::Cards)): what programs have opened, their memory there, and what they
//! wait for. The host has the way to the card ([`Graphics`]).
//!
//! A piece of the card's memory is a file in memory of a fixed size. So the program maps it, passes it on and shows it
//! to the window server as it does with every such file, and it counts as the program's own. What a program waits for is a
//! counter that goes up once.

use super::group::{Group, HasOpenFiles, Touched};
use super::memory::{Memories, Memory};
use crate::files::Hold;
use crate::ram::PipeTable;
use crate::{Card, Counter, HostError, Node, Pipes, Reader};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The most open cards of all programs in the group, as the host has it.
const MAX_CARDS: usize = 64;
/// Pieces of memory of one open card.
const MAX_BLOBS: usize = 4096;
/// Queues with an order of their own.
const TIMELINES: u32 = 64;
/// All memory of the card comes in multiples of this.
pub const CARD_STEP: u64 = 64 << 10;

/// The host's way to the graphics card.
pub trait Graphics<M>: Send {
    /// For one open card. `Io` if there is no card now.
    fn open(&mut self) -> Result<Box<dyn Connection<M>>, HostError>;
}

/// Memory that a program shares with the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShownArea {
    pub number: u32,
    /// All its bytes.
    pub size: u64,
    pub reader: Reader,
}

/// One open card. Dropping it ends it, with all its areas.
pub trait Connection<M>: Send {
    /// What the renderer can do, in its own form.
    fn capset(&self) -> &[u8];
    /// Show the next `len` bytes of an area to the card. The area is there after the piece that makes it complete. After an error nothing is left of it.
    fn show(&mut self, area: ShownArea, memory: &mut M, len: u64) -> Result<(), HostError>;
    fn drop_area(&mut self, number: u32);
    /// Returns the number that [`Connection::done`] reaches when the commands and all before them in the timeline have been carried
    /// out. `Busy`: again later.
    fn submit(&mut self, timeline: u32, commands: &[u8]) -> Result<u64, HostError>;
    fn done(&self, timeline: u32) -> u64;
    /// The card is gone for this connection, for good.
    fn is_lost(&self) -> bool;
}

pub(super) struct AllCards<M> {
    graphics: Option<Box<dyn Graphics<M>>>,
    open: BTreeMap<Card, OpenCard<M>>,
    next: Card,
}

struct OpenCard<M> {
    holds: u32,
    /// `None` until something needs it: many programs open the card only to see what it is.
    connection: Option<Box<dyn Connection<M>>>,
    /// By the program's number for them (a GEM handle).
    blobs: BTreeMap<u32, Blob>,
    /// The number of the last area. The card may still use an old one for a while, so they are not used again.
    last: u32,
    fences: Vec<Fence>,
}

#[derive(Clone, Copy)]
struct Blob {
    node: Node,
    area: u32,
    size: u64,
}

struct Fence {
    timeline: u32,
    number: u64,
    /// Held here too.
    counter: Counter,
}

impl<M> Default for AllCards<M> {
    fn default() -> Self {
        AllCards {
            graphics: None,
            open: BTreeMap::new(),
            next: 0,
        }
    }
}

impl<M: Memory> AllCards<M> {
    pub fn create(&mut self) -> Result<Card, HostError> {
        if self.graphics.is_none() {
            return Err(HostError::NotFound);
        }
        if self.open.len() >= MAX_CARDS {
            return Err(HostError::NoMemory);
        }
        let card = self.next;
        self.next = card.wrapping_add(1);
        let new = OpenCard {
            holds: 1,
            connection: None,
            blobs: BTreeMap::new(),
            last: 0,
            fences: Vec::new(),
        };
        self.open.insert(card, new);
        Ok(card)
    }

    pub fn hold(&mut self, card: Card) {
        if let Some(open) = self.open.get_mut(&card) {
            open.holds = open.holds.saturating_add(1);
        }
    }

    /// Returns what to release after the last one, and what is done now.
    fn release(&mut self, card: Card) -> Option<(Vec<Node>, Vec<Counter>)> {
        let open = self.open.get_mut(&card)?;
        open.holds = open.holds.saturating_sub(1);
        if open.holds > 0 {
            return None;
        }
        let open = self.open.remove(&card)?;
        let nodes = open.blobs.into_values().map(|blob| blob.node).collect();
        // Nobody will say more about these.
        let counters = open.fences.into_iter().map(|fence| fence.counter).collect();
        Some((nodes, counters))
    }

    fn get(&mut self, card: Card) -> Result<&mut OpenCard<M>, HostError> {
        let open = self.open.get_mut(&card).ok_or(HostError::NotFound)?;
        if open.connection.is_none() {
            let graphics = self.graphics.as_mut().ok_or(HostError::Io)?;
            open.connection = Some(graphics.open()?);
        }
        Ok(open)
    }

    pub fn capset(&mut self, card: Card) -> Result<Vec<u8>, HostError> {
        Ok(self.get(card)?.connected()?.capset().into())
    }

    /// New memory for `process`. Returns the program's number for it.
    pub fn create_blob(
        &mut self,
        card: Card,
        size: u64,
        reader: Reader,
        process: u32,
        memories: &mut Memories<M>,
    ) -> Result<u32, HostError> {
        let open = self.get(card)?;
        if open.blobs.len() >= MAX_BLOBS {
            return Err(HostError::NoMemory);
        }
        let node = memories.create_fixed(process, size)?;
        let added = open.add(node, reader, memories);
        if added.is_err() {
            memories.release(node);
        }
        added
    }

    /// Memory from another open card, or from this one. The same memory has the same number as long as it has any.
    pub fn import_blob(
        &mut self,
        card: Card,
        node: Node,
        memories: &mut Memories<M>,
    ) -> Result<u32, HostError> {
        let open = self.get(card)?;
        if let Some((number, _)) = open.blobs.iter().find(|(_, blob)| blob.node == node) {
            return Ok(*number);
        }
        if !memories.is_fixed(node) {
            return Err(HostError::NotSupported);
        }
        if open.blobs.len() >= MAX_BLOBS {
            return Err(HostError::NoMemory);
        }
        memories.hold(node);
        let added = open.add(node, Reader::Vulkan, memories);
        if added.is_err() {
            memories.release(node);
        }
        added
    }

    /// The memory with this number, the card's number for it, and its size.
    pub fn blob(&self, card: Card, number: u32) -> Result<(Node, u32, u64), HostError> {
        let blob = self.open.get(&card).and_then(|o| o.blobs.get(&number));
        let blob = blob.ok_or(HostError::NotFound)?;
        Ok((blob.node, blob.area, blob.size))
    }

    /// Whether this is memory of the open card.
    pub fn has_memory(&self, card: Card, node: Node) -> bool {
        let open = self.open.get(&card);
        open.is_some_and(|open| open.blobs.values().any(|blob| blob.node == node))
    }

    /// Returns the memory, to release it.
    pub fn close_blob(&mut self, card: Card, number: u32) -> Result<Node, HostError> {
        let open = self.open.get_mut(&card).ok_or(HostError::NotFound)?;
        let blob = open.blobs.remove(&number).ok_or(HostError::NotFound)?;
        if let Some(connection) = &mut open.connection {
            connection.drop_area(blob.area);
        }
        Ok(blob.node)
    }

    /// Returns a counter that goes up when the commands have been carried out, if the program wants one. It holds that once.
    pub fn submit(
        &mut self,
        card: Card,
        timeline: u32,
        commands: &[u8],
        fence: bool,
        pipes: &mut PipeTable,
    ) -> Result<Option<Counter>, HostError> {
        if timeline >= TIMELINES {
            return Err(HostError::BadName);
        }
        let open = self.get(card)?;
        // Before the commands are on their way, since they cannot be called back.
        let counter = match fence {
            true => Some(pipes.create_counter(0)?),
            false => None,
        };
        let connection = open.connected()?;
        let sent = if connection.is_lost() {
            Err(HostError::Io)
        } else {
            connection.submit(timeline, commands)
        };
        match (sent, counter) {
            (Ok(number), Some(counter)) => {
                pipes.hold_counter(counter);
                open.fences.push(Fence {
                    timeline,
                    number,
                    counter,
                });
            }
            (Err(_), Some(counter)) => pipes.release_counter(counter),
            _ => {}
        }
        sent.map(|_| counter)
    }

    /// The fences that have been passed, which nobody waits for any more here.
    fn passed(&mut self) -> Vec<Counter> {
        let mut passed = Vec::new();
        for open in self.open.values_mut() {
            let Some(connection) = &open.connection else {
                continue;
            };
            let lost = connection.is_lost();
            let done = |fence: &mut Fence| lost || connection.done(fence.timeline) >= fence.number;
            passed.extend(open.fences.extract_if(.., done).map(|fence| fence.counter));
        }
        passed
    }
}

impl<M: Memory> OpenCard<M> {
    fn connected(&mut self) -> Result<&mut (dyn Connection<M> + 'static), HostError> {
        self.connection.as_deref_mut().ok_or(HostError::Io)
    }

    /// Show the memory to the card. Returns the program's number: the lowest free one, as on Linux.
    fn add(
        &mut self,
        node: Node,
        reader: Reader,
        memories: &mut Memories<M>,
    ) -> Result<u32, HostError> {
        let size = memories.metadata(node)?.size;
        let area = self.last.checked_add(1).ok_or(HostError::NoMemory)?;
        // Whatever comes of it, the number has been used.
        self.last = area;
        let shown = ShownArea {
            number: area,
            size,
            reader,
        };
        let connection = self.connected()?;
        let mut at = 0u64;
        while at < size {
            let left = size.saturating_sub(at);
            let piece = memories.map(node, at, left, true);
            // It was made in one go, so each piece starts where the last one ended.
            let (len, memory) = match piece {
                Ok((start, len, memory)) if start == at && len != 0 => (len.min(left), memory),
                other => {
                    if at != 0 {
                        connection.drop_area(area);
                    }
                    return Err(other.err().unwrap_or(HostError::Io));
                }
            };
            connection.show(shown, memory, len)?;
            at = at.saturating_add(len);
        }
        let taken = self.blobs.keys().zip(1u32..);
        let gap = taken.take_while(|(number, free)| *number == free).count();
        let number = u32::try_from(gap).map_err(|_| HostError::NoMemory)?;
        let number = number.saturating_add(1);
        self.blobs.insert(number, Blob { node, area, size });
        Ok(number)
    }
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// Programs find a graphics card from now on, in `/dev/dri` and `/sys`.
    pub fn set_graphics(&mut self, graphics: Box<dyn Graphics<M>>) {
        self.cards.graphics = Some(graphics);
        self.folders.add_card();
    }

    /// The card has done something: look who waited for it. Then the host asks [`Group::woken`].
    pub fn look_at_cards(&mut self) {
        let passed = self.cards.passed();
        self.pass(passed);
    }

    pub(super) fn release_card(&mut self, card: Card) {
        if let Some((nodes, counters)) = self.cards.release(card) {
            self.pass(counters);
            nodes.into_iter().for_each(|n| self.release(Hold::Node(n)));
        }
    }

    fn pass(&mut self, counters: Vec<Counter>) {
        for counter in counters {
            self.pipes.add(counter, 1);
            self.touched.push(Touched::Counter(counter));
            self.release(Hold::Counter(counter));
        }
    }
}

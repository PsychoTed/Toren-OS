// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB 2.0 hubs (USB 2.0 chapter 11): hub class requests, the hub
//! descriptor, where a device sits behind hubs (route string and
//! Transaction Translator) and the per-port state machine. The driver side
//! (control transfers, slots) is in `target/hub.rs`; this part is pure so
//! the host unit tests cover it.

use core::fmt;

/// GET_DESCRIPTOR(Hub): bmRequestType 0xa0, bRequest 6, wValue 0x2900.
pub const GET_HUB_DESCRIPTOR: u64 = 0x2900_06a0;
/// GET_STATUS(port): bmRequestType 0xa3, bRequest 0, wIndex = port.
const GET_PORT_STATUS: u64 = 0x00a3;
/// SET_FEATURE / CLEAR_FEATURE to a port: bmRequestType 0x23.
const SET_PORT_FEATURE: u64 = 0x0323;
const CLEAR_PORT_FEATURE: u64 = 0x0123;

pub const PORT_RESET: u16 = 4;
pub const PORT_POWER: u16 = 8;
/// C_PORT_CONNECTION; the change features follow in wPortChange bit order.
const C_PORT_CONNECTION: u16 = 16;

// wPortStatus (USB 2.0, table 11-21).
const CONNECTION: u16 = 1;
const ENABLE: u16 = 1 << 1;
const OVER_CURRENT: u16 = 1 << 3;
const RESET: u16 = 1 << 4;
const LOW_SPEED: u16 = 1 << 9;
const HIGH_SPEED: u16 = 1 << 10;
// wPortChange (table 11-22): connection, enable, suspend, over-current, reset.
const C_CONNECTION: u16 = 1;
const C_ENABLE: u16 = 1 << 1;
pub const CHANGE_BITS: u16 = 0x1f;

/// A route string holds 4 bits per tier: ports above 15 cannot be
/// addressed through a hub (xHCI 8.9), and Linux drives at most 15 too.
pub const MAX_HUB_PORTS: u8 = 15;
/// USB 2.0 allows five hubs in a chain (seven tiers with the host and the
/// device); the route string has room for exactly five hops.
pub const MAX_DEPTH: u8 = 5;

const DEBOUNCE_NS: u64 = 100_000_000;
/// A USB 2.0 hub drives reset 10-20 ms; give up after 50 polls 10 ms
/// apart (Linux HUB_RESET_TIMEOUT is 800 ms).
const RESET_POLL_NS: u64 = 10_000_000;
const RESET_POLLS: u8 = 50;
/// TRSTRCY, as after a root port reset.
const RESET_RECOVERY_NS: u64 = 10_000_000;
/// USB 2.0 11.23.2.1 bPwrOn2PwrGood is in 2 ms units; Linux waits at least 100 ms.
const MIN_POWER_GOOD_NS: u64 = 100_000_000;
/// Address attempts per connection, as on root ports.
pub const ADDRESS_ATTEMPTS: u8 = 3;

pub fn port_status(port: u8) -> u64 {
    GET_PORT_STATUS | (u64::from(port) << 32)
}

pub fn set_port_feature(feature: u16, port: u8) -> u64 {
    SET_PORT_FEATURE | (u64::from(feature) << 16) | (u64::from(port) << 32)
}

pub fn clear_port_feature(feature: u16, port: u8) -> u64 {
    CLEAR_PORT_FEATURE | (u64::from(feature) << 16) | (u64::from(port) << 32)
}

/// CLEAR_TT_BUFFER (USB 2.0 11.24.2.3) for endpoint 0 of the device at
/// `address`, one direction: bmRequestType 0x23, bRequest 8, wValue =
/// endpoint 0 | address << 4 | control type (0) << 11 | IN << 15, wIndex 1
/// (a single-TT hub). After a split transaction error the TT may keep the
/// failed transaction; Linux clears both directions of a control endpoint.
pub fn clear_tt_buffer(address: u8, inbound: bool) -> u64 {
    let value = (u64::from(address & 0x7f) << 4) | (u64::from(inbound) << 15);
    0x0823 | (value << 16) | (1 << 32)
}

/// The change features to clear for `change`, as CLEAR_FEATURE selectors.
pub fn change_features(change: u16) -> impl Iterator<Item = u16> {
    (0..5)
        .filter(move |bit| change & (1 << bit) != 0)
        .map(|bit| C_PORT_CONNECTION + bit)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HubDescriptor {
    pub ports: u8,
    /// TT Think Time (wHubCharacteristics bits 6:5), already the xHCI TTT encoding.
    pub think_time: u8,
    /// Time from port power on until power is good, at least 100 ms.
    pub power_good_ns: u64,
}

/// USB 2.0 hub descriptor (11.23.2.1, type 0x29).
pub fn hub_descriptor(bytes: &[u8]) -> Option<HubDescriptor> {
    let header = bytes.get(..7)?;
    if header[1] != 0x29 || usize::from(header[0]) < 7 || usize::from(header[0]) > bytes.len() {
        return None;
    }
    let characteristics = u16::from_le_bytes([header[3], header[4]]);
    Some(HubDescriptor {
        ports: header[2],
        think_time: ((characteristics >> 5) & 3) as u8,
        power_good_ns: (u64::from(header[5]) * 2_000_000).max(MIN_POWER_GOOD_NS),
    })
}

/// xHCI speed ID (default PSI) of a device on a USB 2.0 hub port.
pub fn port_speed(status: u16) -> u32 {
    if status & LOW_SPEED != 0 {
        2
    } else if status & HIGH_SPEED != 0 {
        3
    } else {
        1
    }
}

/// Where a device sits: its root port and the hub ports below it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Location {
    pub root_port: u8,
    /// xHCI route string: the hub port of tier `n` in bits `4n+3..4n`.
    pub route: u32,
    /// Hubs between the root port and the device.
    pub depth: u8,
    /// The high-speed hub whose Transaction Translator serves a low- or
    /// full-speed device, and the port on it (0 when none is needed).
    pub tt_slot: u8,
    pub tt_port: u8,
}

impl Location {
    pub fn root(port: u8) -> Self {
        Self {
            root_port: port,
            ..Self::default()
        }
    }

    /// The device on `port` of the hub at `self` (slot `hub_slot`, xHCI
    /// speed `hub_speed`). `None` past five hubs or above port 15.
    pub fn child(self, hub_slot: u8, hub_speed: u32, port: u8, speed: u32) -> Option<Self> {
        if self.depth >= MAX_DEPTH || port == 0 || port > MAX_HUB_PORTS {
            return None;
        }
        // A low- or full-speed device below a high-speed hub uses that hub's
        // TT; deeper full-speed hubs pass on the TT that serves them.
        let (tt_slot, tt_port) = if hub_speed == 3 && matches!(speed, 1 | 2) {
            (hub_slot, port)
        } else {
            (self.tt_slot, self.tt_port)
        };
        Some(Self {
            root_port: self.root_port,
            route: self.route | (u32::from(port) << (4 * u32::from(self.depth))),
            depth: self.depth + 1,
            tt_slot,
            tt_port,
        })
    }

    /// The device at `other` is this one or sits below it.
    pub fn contains(self, other: Self) -> bool {
        let mask = (1u32 << (4 * u32::from(self.depth))) - 1;
        other.root_port == self.root_port
            && other.depth >= self.depth
            && other.route & mask == self.route
    }

    /// The first three Slot Context words (xHCI 6.2.2): route string,
    /// speed, Context Entries, root hub port and TT; `hub` sets the Hub bit,
    /// Number of Ports and (high-speed hubs only) TT Think Time.
    pub fn slot_context(self, speed: u32, entries: u32, hub: Option<(u8, u8)>) -> [u32; 3] {
        let (hub_bit, ports, think_time) = match hub {
            Some((ports, think_time)) => (1 << 26, ports, if speed == 3 { think_time } else { 0 }),
            None => (0, 0, 0),
        };
        [
            self.route | (speed << 20) | hub_bit | (entries << 27),
            (u32::from(self.root_port) << 16) | (u32::from(ports) << 24),
            u32::from(self.tt_slot)
                | (u32::from(self.tt_port) << 8)
                | (u32::from(think_time) << 16),
        ]
    }
}

/// "root port 3" for a device on a root port (unchanged from before hub
/// support), "hub port 3.1.4" for one behind hubs (root port, then the
/// hub ports, as Linux names devices 1-3.1.4).
impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.depth == 0 {
            return write!(f, "root port {}", self.root_port);
        }
        write!(f, "hub port {}", self.root_port)?;
        for tier in 0..self.depth {
            write!(f, ".{}", (self.route >> (4 * u32::from(tier))) & 15)?;
        }
        Ok(())
    }
}

/// What the driver does after a port status read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Nothing,
    /// The device on the port is gone (or replaced): retire its slot and
    /// everything below it.
    Detach,
    /// Send SET_FEATURE(PORT_RESET).
    Reset,
    /// Reset and recovery done: enumerate a device of this xHCI speed.
    Enumerate(u32),
    /// Reset timed out or the port broke; wait for a new connection.
    Fail,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HubPort {
    #[default]
    Empty,
    Debounce(u64),
    /// Read the port again at `poll`, at most `left` more times. (One
    /// timestamp per port keeps a hub's state small: it lives in a slot
    /// entry on the driver's 16 KiB stack.)
    Reset {
        poll: u64,
        left: u8,
    },
    Recover(u64),
    /// Enumerated (or tried and skipped): left alone until it changes.
    Present,
    Failed,
}

impl HubPort {
    pub fn deadline(self) -> Option<u64> {
        match self {
            Self::Debounce(at) | Self::Recover(at) | Self::Reset { poll: at, .. } => Some(at),
            _ => None,
        }
    }

    /// Waiting for reset or reset recovery: the port's device is (or is
    /// about to be) at the default address 0.
    pub fn in_reset(self) -> bool {
        matches!(self, Self::Reset { .. } | Self::Recover(_))
    }

    /// After GET_STATUS; the caller has already cleared the change bits.
    /// `may_reset` false: another port is resetting or recovering, so a
    /// debounced port waits (only one device at address 0 at a time, as
    /// Linux's address0 lock; DOS-213).
    pub fn observe(&mut self, status: u16, change: u16, now: u64, may_reset: bool) -> Step {
        let had_device = matches!(self, Self::Present);
        if status & CONNECTION == 0 {
            let was = *self;
            *self = Self::Empty;
            return if matches!(was, Self::Empty) {
                Step::Nothing
            } else {
                Step::Detach
            };
        }
        if status & OVER_CURRENT != 0 {
            *self = Self::Failed;
            return Step::Detach;
        }
        if change & C_CONNECTION != 0 || matches!(self, Self::Empty) {
            *self = Self::Debounce(now.saturating_add(DEBOUNCE_NS));
            return if had_device {
                Step::Detach
            } else {
                Step::Nothing
            };
        }
        match *self {
            Self::Debounce(at) if now >= at && !may_reset => {
                *self = Self::Debounce(now.saturating_add(RESET_POLL_NS));
                Step::Nothing
            }
            Self::Debounce(at) if now >= at => {
                *self = Self::resetting(now);
                Step::Reset
            }
            Self::Reset { poll, left } => {
                if status & (RESET | ENABLE) == ENABLE {
                    *self = Self::Recover(now.saturating_add(RESET_RECOVERY_NS));
                    Step::Nothing
                } else if now < poll {
                    // Read early (a change report): the timer stays.
                    Step::Nothing
                } else if left == 0 {
                    *self = Self::Failed;
                    Step::Fail
                } else {
                    *self = Self::Reset {
                        poll: now.saturating_add(RESET_POLL_NS),
                        left: left - 1,
                    };
                    Step::Nothing
                }
            }
            Self::Recover(at) if now >= at => {
                if status & ENABLE != 0 {
                    *self = Self::Present;
                    Step::Enumerate(port_speed(status))
                } else {
                    *self = Self::Failed;
                    Step::Fail
                }
            }
            // The hub disabled the port (babble, error): the device is lost.
            Self::Present if change & C_ENABLE != 0 && status & ENABLE == 0 => {
                *self = Self::Failed;
                Step::Detach
            }
            _ => Step::Nothing,
        }
    }

    /// A port that is reset again (address retry).
    pub fn resetting(now: u64) -> Self {
        Self::Reset {
            poll: now.saturating_add(RESET_POLL_NS),
            left: RESET_POLLS,
        }
    }
}

/// One hub's state in the driver.
#[derive(Clone, Copy, Debug)]
pub struct Hub {
    pub ports: u8,
    /// Port power is good from this time on; ports are read after it.
    pub settle: u64,
    /// Ports whose status must be read (bit n = port n), from the status
    /// change endpoint and, after power on, every port once.
    pub changed: u16,
    pub states: [HubPort; MAX_HUB_PORTS as usize],
    pub attempts: [u8; MAX_HUB_PORTS as usize],
}

impl Hub {
    pub fn new(ports: u8, settle: u64) -> Self {
        let ports = ports.min(MAX_HUB_PORTS);
        Self {
            ports,
            settle,
            changed: (((1u32 << ports) - 1) << 1) as u16,
            states: [HubPort::Empty; MAX_HUB_PORTS as usize],
            attempts: [0; MAX_HUB_PORTS as usize],
        }
    }

    /// A status change endpoint report: bit 0 is the hub itself, bit n port n.
    pub fn note_changes(&mut self, bitmap: &[u8]) {
        let mut bits = 0u32;
        for (index, byte) in bitmap.iter().take(2).enumerate() {
            bits |= u32::from(*byte) << (8 * index);
        }
        let mask = ((1u32 << self.ports) - 1) << 1;
        self.changed |= (bits & mask) as u16;
    }

    /// Ports to read now: changed ones, and those whose timer is due.
    pub fn due(&self, port: u8, now: u64) -> bool {
        now >= self.settle
            && (self.changed & (1 << port) != 0
                || self.states[usize::from(port) - 1]
                    .deadline()
                    .is_some_and(|at| now >= at))
    }

    /// The next time this hub needs attention, if it waits for a timer.
    pub fn next_deadline(&self, now: u64) -> Option<u64> {
        if now < self.settle {
            return Some(self.settle);
        }
        self.states[..usize::from(self.ports)]
            .iter()
            .filter_map(|state| state.deadline())
            .min()
    }

    /// A port is resetting or recovering from reset.
    pub fn any_in_reset(&self) -> bool {
        self.states[..usize::from(self.ports)]
            .iter()
            .any(|state| state.in_reset())
    }

    /// No port waits for a timer or a status read (the boot scan is done).
    pub fn settled(&self) -> bool {
        self.changed == 0
            && self.states[..usize::from(self.ports)]
                .iter()
                .all(|state| state.deadline().is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_tt_buffer_request() {
        // Address 0, IN: wValue 0x8000, wIndex 1, wLength 0.
        assert_eq!(clear_tt_buffer(0, true), 0x0000_0001_8000_0823);
        assert_eq!(clear_tt_buffer(5, false), 0x0000_0001_0050_0823);
    }

    #[test]
    fn encodes_hub_class_requests() {
        assert_eq!(port_status(3), 0x0000_0003_0000_00a3);
        assert_eq!(set_port_feature(PORT_RESET, 2), 0x0000_0002_0004_0323);
        assert_eq!(set_port_feature(PORT_POWER, 15), 0x0000_000f_0008_0323);
        assert_eq!(clear_port_feature(20, 1), 0x0000_0001_0014_0123);
        assert_eq!(
            change_features(0b10011).collect::<Vec<_>>(),
            vec![16, 17, 20]
        );
    }

    #[test]
    fn parses_hub_descriptors() {
        // QEMU usb-hub: 8 ports, individual power switching, 2 ms power good.
        let qemu = [0x0a, 0x29, 0x08, 0x0a, 0x00, 0x01, 0x00, 0x00, 0x00, 0xff];
        assert_eq!(
            hub_descriptor(&qemu),
            Some(HubDescriptor {
                ports: 8,
                think_time: 0,
                power_good_ns: 100_000_000,
            })
        );
        // A high-speed hub, 4 ports, TT think time 32 FS bit times, 200 ms.
        let hs = [0x09, 0x29, 0x04, 0x60, 0x00, 100, 0x32, 0x00, 0xff];
        let parsed = hub_descriptor(&hs).unwrap();
        assert_eq!((parsed.ports, parsed.think_time), (4, 3));
        assert_eq!(parsed.power_good_ns, 200_000_000);
        // Wrong type, truncated, bLength past the data.
        assert_eq!(hub_descriptor(&[0x09, 0x2a, 4, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(hub_descriptor(&qemu[..6]), None);
        assert_eq!(hub_descriptor(&[0x20, 0x29, 4, 0, 0, 0, 0]), None);
    }

    #[test]
    fn port_speeds_map_to_xhci_speed_ids() {
        assert_eq!(port_speed(CONNECTION | ENABLE), 1);
        assert_eq!(port_speed(CONNECTION | ENABLE | LOW_SPEED), 2);
        assert_eq!(port_speed(CONNECTION | ENABLE | HIGH_SPEED), 3);
    }

    #[test]
    fn routes_and_transaction_translators() {
        let root = Location::root(2);
        assert_eq!(root.to_string(), "root port 2");
        // A high-speed hub (slot 1) on root port 2; a full-speed keyboard on
        // its port 3 needs that hub's TT.
        let keyboard = root.child(1, 3, 3, 1).unwrap();
        assert_eq!(
            keyboard,
            Location {
                root_port: 2,
                route: 3,
                depth: 1,
                tt_slot: 1,
                tt_port: 3,
            }
        );
        assert_eq!(keyboard.to_string(), "hub port 2.3");
        // A high-speed device on the same hub: no TT.
        assert_eq!(root.child(1, 3, 4, 3).unwrap().tt_slot, 0);
        // A full-speed hub (slot 2) on port 1 of the high-speed hub, a
        // low-speed mouse on its port 5: the TT stays the first hub's port 1.
        let fs_hub = root.child(1, 3, 1, 1).unwrap();
        let mouse = fs_hub.child(2, 1, 5, 2).unwrap();
        assert_eq!((mouse.route, mouse.depth), (0x51, 2));
        assert_eq!((mouse.tt_slot, mouse.tt_port), (1, 1));
        assert_eq!(mouse.to_string(), "hub port 2.1.5");
        // Full-speed hub on a root port: no TT anywhere (the root port has its own).
        assert_eq!(Location::root(1).child(1, 1, 2, 2).unwrap().tt_slot, 0);
    }

    #[test]
    fn nesting_and_port_limits() {
        let mut location = Location::root(1);
        for depth in 1..=MAX_DEPTH {
            location = location.child(depth, 3, 15, 3).unwrap();
        }
        assert_eq!(location.route, 0xfffff);
        assert_eq!(location.child(6, 3, 1, 3), None);
        assert_eq!(Location::root(1).child(1, 3, 16, 3), None);
        assert_eq!(Location::root(1).child(1, 3, 0, 3), None);
    }

    #[test]
    fn contains_matches_the_subtree() {
        let hub = Location::root(1).child(1, 3, 2, 3).unwrap();
        let below = hub.child(2, 3, 4, 1).unwrap();
        let sibling = Location::root(1).child(1, 3, 3, 1).unwrap();
        assert!(Location::root(1).contains(hub));
        assert!(hub.contains(hub) && hub.contains(below));
        assert!(!hub.contains(sibling) && !below.contains(hub));
        assert!(!Location::root(2).contains(hub));
    }

    #[test]
    fn slot_context_words() {
        let keyboard = Location::root(2).child(1, 3, 3, 1).unwrap();
        assert_eq!(
            keyboard.slot_context(1, 1, None),
            [3 | (1 << 20) | (1 << 27), 2 << 16, 1 | (3 << 8)]
        );
        // A high-speed hub: Hub bit, 4 ports, TT think time 3, EP 1 IN = DCI 3.
        assert_eq!(
            Location::root(5).slot_context(3, 3, Some((4, 3))),
            [
                (3 << 20) | (1 << 26) | (3 << 27),
                (5 << 16) | (4 << 24),
                3 << 16
            ]
        );
        // TT think time applies to high-speed hubs only.
        assert_eq!(Location::root(5).slot_context(1, 3, Some((4, 3)))[2], 0);
    }

    #[test]
    fn one_port_resets_at_a_time() {
        let mut port = HubPort::Debounce(0);
        // Another port is resetting: wait one poll interval, no reset.
        assert_eq!(port.observe(CONNECTION, 0, 5, false), Step::Nothing);
        assert_eq!(port, HubPort::Debounce(5 + RESET_POLL_NS));
        assert!(!port.in_reset());
        assert_eq!(
            port.observe(CONNECTION, 0, 5 + RESET_POLL_NS, true),
            Step::Reset
        );
        assert!(port.in_reset());
    }

    #[test]
    fn port_attach_reset_and_enumerate() {
        let connected = CONNECTION;
        let mut port = HubPort::Empty;
        assert_eq!(port.observe(0, 0, 0, true), Step::Nothing);
        assert_eq!(
            port.observe(connected, C_CONNECTION, 0, true),
            Step::Nothing
        );
        assert_eq!(port, HubPort::Debounce(DEBOUNCE_NS));
        assert_eq!(
            port.observe(connected, 0, DEBOUNCE_NS - 1, true),
            Step::Nothing
        );
        assert_eq!(port.observe(connected, 0, DEBOUNCE_NS, true), Step::Reset);
        // Still resetting: poll again later.
        let now = DEBOUNCE_NS + RESET_POLL_NS;
        assert_eq!(port.observe(connected | RESET, 0, now, true), Step::Nothing);
        assert_eq!(port.deadline(), Some(now + RESET_POLL_NS));
        // Reset done (C_PORT_RESET already cleared by the caller).
        let enabled = connected | ENABLE | LOW_SPEED;
        assert_eq!(port.observe(enabled, 1 << 4, now, true), Step::Nothing);
        assert_eq!(port, HubPort::Recover(now + RESET_RECOVERY_NS));
        assert_eq!(
            port.observe(enabled, 0, now + RESET_RECOVERY_NS, true),
            Step::Enumerate(2)
        );
        assert_eq!(port, HubPort::Present);
        assert_eq!(port.deadline(), None);
        // Unplugged.
        assert_eq!(port.observe(0, C_CONNECTION, now, true), Step::Detach);
        assert_eq!(port, HubPort::Empty);
    }

    #[test]
    fn port_failures() {
        let mut port = HubPort::resetting(0);
        let mut now = 0;
        for _ in 0..RESET_POLLS {
            now += RESET_POLL_NS;
            assert_eq!(
                port.observe(CONNECTION | RESET, 0, now, true),
                Step::Nothing
            );
        }
        // An early read (change report) neither fails nor uses a poll.
        assert_eq!(
            port.observe(CONNECTION | RESET, 0, now, true),
            Step::Nothing
        );
        now += RESET_POLL_NS;
        assert_eq!(port.observe(CONNECTION | RESET, 0, now, true), Step::Fail);
        assert_eq!(port, HubPort::Failed);
        // A failed port waits for a new connection, which debounces again.
        assert_eq!(port.observe(CONNECTION, 0, 1, true), Step::Nothing);
        assert_eq!(
            port.observe(CONNECTION, C_CONNECTION, 1, true),
            Step::Nothing
        );
        assert!(matches!(port, HubPort::Debounce(_)));
        // Replaced device: detach the old one, debounce the new one.
        let mut port = HubPort::Present;
        assert_eq!(
            port.observe(CONNECTION | ENABLE, C_CONNECTION, 5, true),
            Step::Detach
        );
        assert!(matches!(port, HubPort::Debounce(_)));
        // Port disabled by the hub.
        let mut port = HubPort::Present;
        assert_eq!(port.observe(CONNECTION, C_ENABLE, 5, true), Step::Detach);
        assert_eq!(port, HubPort::Failed);
        // Over-current.
        let mut port = HubPort::Present;
        assert_eq!(
            port.observe(CONNECTION | ENABLE | OVER_CURRENT, 1 << 3, 5, true),
            Step::Detach
        );
        // Recovery ends with the port disabled.
        let mut port = HubPort::Recover(0);
        assert_eq!(port.observe(CONNECTION, 0, 0, true), Step::Fail);
    }

    #[test]
    fn hub_state_stays_small() {
        assert_eq!(core::mem::size_of::<HubPort>(), 16);
        assert!(core::mem::size_of::<Hub>() <= 272);
    }

    #[test]
    fn hub_change_bitmap_and_timers() {
        let mut hub = Hub::new(4, 100);
        assert_eq!(hub.changed, 0b11110);
        assert!(!hub.due(1, 99));
        assert!(hub.due(1, 100));
        assert_eq!(hub.next_deadline(0), Some(100));
        hub.changed = 0;
        assert!(hub.settled());
        // Bit 0 (hub status) and ports beyond the hub are ignored.
        hub.note_changes(&[0b1100_0101]);
        assert_eq!(hub.changed, 0b00100);
        hub.changed = 0;
        hub.states[1] = HubPort::Debounce(500);
        assert!(!hub.settled());
        assert_eq!(hub.next_deadline(200), Some(500));
        assert!(hub.due(2, 500) && !hub.due(1, 500));
        // More than 15 ports: the first 15.
        let big = Hub::new(20, 0);
        assert_eq!((big.ports, big.changed), (15, 0xfffe));
        let mut big = big;
        big.changed = 0;
        big.note_changes(&[0xff, 0xff, 0xff]);
        assert_eq!(big.changed, 0xfffe);
    }
}

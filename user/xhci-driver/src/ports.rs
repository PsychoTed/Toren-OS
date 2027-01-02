// SPDX-License-Identifier: MIT OR Apache-2.0

pub const PORT_POWER_CONTROL: u32 = 1 << 3;
pub const PORT_POWER: u32 = 1 << 9;
pub const CONNECTED: u32 = 1;
const ENABLED: u32 = 1 << 1;
pub const CONNECTION_CHANGE: u32 = 1 << 17;
pub const CHANGE_FLAGS: u32 = 0x7f << 17;
const RESET: u32 = 1 << 4;
const WARM_RESET: u32 = 1 << 31;
const RESET_CHANGE: u32 = 1 << 21;
const WARM_RESET_CHANGE: u32 = 1 << 19;
const DEBOUNCE_NS: u64 = 100_000_000;
const RESET_TIMEOUT_NS: u64 = 200_000_000;
const RESET_RECOVERY_NS: u64 = 10_000_000;
/// How long a device waits before it asks again whether its port may be reset.
const TURN_NS: u64 = 10_000_000;
const PORT_RW_STATE: u32 = (0xf << 5) | PORT_POWER | (3 << 14) | (7 << 25);
const SUPPORTED_PROTOCOL: u32 = 2;
const USB_PROTOCOL_NAME: u32 = u32::from_le_bytes(*b"USB ");
const MAX_CAPABILITIES: usize = 64;
/// Root ports the driver tracks. MaxPorts may be up to 255, but real
/// controllers have far fewer (Intel PCHs ~26, AMD ~12); Linux likewise
/// drives at most 31 ports per root hub and ignores the rest. Keeping the
/// per-port state small leaves stack headroom on the 16 KiB user stack.
pub const MAX_PORTS: usize = 64;
/// The largest MaxPorts value (HCSPARAMS1 bits 31:24).
pub const MAX_ROOT_PORTS: usize = u8::MAX as usize;

pub fn power_write(hccparams1: u32, portsc: u32) -> Option<u32> {
    // Keep only RWS fields. In particular, writing back PED or the
    // change flags would clear state, and reset/link strobes must stay zero.
    (hccparams1 & PORT_POWER_CONTROL != 0 && portsc & PORT_POWER == 0)
        .then_some((portsc & PORT_RW_STATE) | PORT_POWER)
}

pub fn acknowledge(status: u32) -> Option<u32> {
    (status & CHANGE_FLAGS != 0).then_some(status & (PORT_RW_STATE | CHANGE_FLAGS))
}

/// Turns a USB 2 port off: its device hears nothing more, and answers nothing, until the port is reset.
pub fn disable_write(status: u32) -> Option<u32> {
    (status & ENABLED != 0).then_some((status & PORT_RW_STATE) | ENABLED)
}

/// Whose turn it is among the USB 2 devices on the root ports. After a reset a device answers at address 0 until it has
/// got its own address, and a controller is not defined with two such devices at once (xHCI 1.2, 5.4.3.4; Linux'
/// address0 lock). On an HP 17-ak0xx none of the two was found then (DOS-378).
#[derive(Clone, Copy, Debug, Default)]
pub struct Turns {
    /// One bit for each port whose device has been reset and not been set up since.
    unaddressed: u64,
    /// During the scan at the start: the only port that may be reset, 0 for none.
    scan: Option<usize>,
    /// The same as `unaddressed` for a port of a hub.
    pub hub: bool,
}

impl Turns {
    /// `port` from 1.
    pub fn may_reset(&self, port: usize) -> bool {
        self.unaddressed == bit(port)
            || !self.hub && self.unaddressed == 0 && self.scan.is_none_or(|turn| turn == port)
    }

    /// The device on `port` has been reset and not been set up since.
    pub fn is_waiting(&self, port: usize) -> bool {
        self.unaddressed & bit(port) != 0
    }

    pub fn is_free(&self) -> bool {
        self.unaddressed == 0
    }

    pub fn scan(&mut self, port: Option<usize>) {
        self.scan = port;
    }

    pub fn reset(&mut self, port: usize) {
        self.unaddressed |= bit(port);
    }

    /// The device has its address, or is gone or turned off.
    pub fn done(&mut self, port: usize) {
        self.unaddressed &= !bit(port);
    }
}

fn bit(port: usize) -> u64 {
    1 << ((port - 1) % MAX_PORTS)
}

/// Read back after acknowledgement to collect changes raised meanwhile.
pub fn drain_status(mut access: impl FnMut(Option<u32>) -> u32) -> Result<u32, &'static str> {
    let mut changes = 0;
    for _ in 0..32 {
        let status = access(None);
        if status == u32::MAX {
            return Err("root port status unavailable");
        }
        if let Some(write) = acknowledge(status) {
            changes |= status & CHANGE_FLAGS;
            access(Some(write));
        } else {
            return Ok(status | changes);
        }
    }
    Err("root port changes did not settle")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Reset(u32),
    Ready,
    ResetComplete,
    Timeout,
}

#[derive(Clone, Copy, Debug)]
pub enum PortState {
    Detached,
    Debounce(u64),
    Link(u64),
    Reset { deadline: u64, warm: bool },
    Recover(u64),
    Ready,
    Failed,
}

impl PortState {
    /// For the hardware log.
    #[cfg(target_os = "none")]
    pub fn name(self) -> &'static str {
        match self {
            Self::Detached => "detached",
            Self::Debounce(_) => "debounce",
            Self::Link(_) => "link training",
            Self::Reset { warm: false, .. } => "reset",
            Self::Reset { warm: true, .. } => "warm reset",
            Self::Recover(_) => "recovery",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }

    pub fn deadline(self) -> Option<u64> {
        match self {
            Self::Debounce(at)
            | Self::Link(at)
            | Self::Reset { deadline: at, .. }
            | Self::Recover(at) => Some(at),
            _ => None,
        }
    }

    pub fn recovery_pending(self) -> bool {
        matches!(self, Self::Recover(_))
    }

    /// Not this port's turn to be reset: a device that would be reset now waits a little longer.
    pub fn wait_for_turn(&mut self, now: u64) {
        if let Self::Debounce(at) = self
            && now >= *at
        {
            *at = now.saturating_add(TURN_NS);
        }
    }

    /// Resets the port although its device is in order, so that the device forgets what it has been told. It then comes back like one
    /// that has just been plugged in. The write for it, if there is a device to reset.
    pub fn start_over(&mut self, major: u8, status: u32, now: u64) -> Action {
        if !matches!(self, Self::Ready) || status & CONNECTED == 0 {
            return Action::None;
        }
        self.reset(status, major == 3, now)
    }

    fn reset(&mut self, status: u32, warm: bool, now: u64) -> Action {
        *self = Self::Reset {
            deadline: now.saturating_add(RESET_TIMEOUT_NS),
            warm,
        };
        Action::Reset((status & PORT_RW_STATE) | if warm { WARM_RESET } else { RESET })
    }

    pub fn observe(&mut self, major: u8, status: u32, now: u64) -> Action {
        if status & CONNECTED == 0 {
            *self = Self::Detached;
            return Action::None;
        }
        if matches!(self, Self::Detached) || status & CONNECTION_CHANGE != 0 {
            let until = now.saturating_add(DEBOUNCE_NS);
            *self = match major {
                2 => Self::Debounce(until),
                3 => Self::Link(until),
                _ => Self::Failed,
            };
        }

        let link_ready = status & (ENABLED | (0xf << 5)) == ENABLED;
        let warm = match *self {
            Self::Link(_) if link_ready => {
                *self = Self::Ready;
                return Action::Ready;
            }
            Self::Debounce(at) if now >= at => false,
            Self::Link(at) if now >= at => true,
            Self::Recover(at) if now >= at => {
                *self = if link_ready {
                    Self::Ready
                } else {
                    Self::Failed
                };
                return if link_ready {
                    Action::None
                } else {
                    Action::Timeout
                };
            }
            Self::Reset { deadline, warm } => {
                let (strobe, change) = if warm {
                    (WARM_RESET, WARM_RESET_CHANGE)
                } else {
                    (RESET, RESET_CHANGE)
                };
                // The status has already been acknowledged. Preserve reset
                // completion even if this read raced its interrupt.
                if link_ready && status & (strobe | change) == change {
                    *self = Self::Recover(now.saturating_add(RESET_RECOVERY_NS));
                    return Action::ResetComplete;
                }
                if now >= deadline {
                    *self = Self::Failed;
                    return Action::Timeout;
                }
                return Action::None;
            }
            _ => return Action::None,
        };
        self.reset(status, warm, now)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Protocol {
    pub major: u8,
    pub slot_type: u8,
}

impl Protocol {
    pub const UNKNOWN: Self = Self {
        major: 0,
        slot_type: 0,
    };
}

pub fn protocols(
    mut offset: u64,
    port_count: usize,
    mut read: impl FnMut(u64) -> Result<u32, &'static str>,
) -> Result<[Protocol; MAX_PORTS], &'static str> {
    if port_count > MAX_ROOT_PORTS {
        return Err("invalid root port count");
    }
    let mut protocols = [Protocol::UNKNOWN; MAX_PORTS];
    for _ in 0..MAX_CAPABILITIES {
        if offset == 0 {
            return Ok(protocols);
        }
        let header = read(offset)?;
        let next = u64::from((header >> 8) & 0xff) * 4;
        if header & 0xff == SUPPORTED_PROTOCOL {
            if next != 0 && next < 16 {
                return Err("truncated Supported Protocol capability");
            }
            let name = read(offset + 4)?;
            let range = read(offset + 8)?;
            if name == USB_PROTOCOL_NAME {
                let first = (range & 0xff) as usize;
                let count = ((range >> 8) & 0xff) as usize;
                let major = (header >> 24) as u8;
                if count != 0 {
                    if major == 0 || first == 0 || first - 1 + count > port_count {
                        return Err("invalid Supported Protocol port range");
                    }
                    let slot_type = (read(offset + 12)? & 0x1f) as u8;
                    let end = (first - 1 + count).min(MAX_PORTS);
                    for entry in protocols.get_mut(first - 1..end).unwrap_or_default() {
                        if entry.major != 0 {
                            return Err("overlapping Supported Protocol port ranges");
                        }
                        *entry = Protocol { major, slot_type };
                    }
                }
            }
        }
        if next == 0 {
            return Ok(protocols);
        }
        offset += next;
    }
    Err("extended capability chain too long")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_power_write_preserves_only_rw_state() {
        const CHANGE_FLAGS: u32 = 0x7f << 17;
        const PED: u32 = 1 << 1;
        let state = (3 << 5) | (1 << 14) | (5 << 25);
        assert_eq!(
            power_write(
                PORT_POWER_CONTROL,
                state | PED | CHANGE_FLAGS | (1 << 4) | (1 << 16) | (1 << 31)
            ),
            Some(state | PORT_POWER)
        );
        assert_eq!(power_write(0, state), None);
        assert_eq!(power_write(PORT_POWER_CONTROL, state | PORT_POWER), None);
    }

    #[test]
    fn one_usb2_device_at_address_0() {
        let attached = CONNECTED | PORT_POWER;
        let mut turns = Turns::default();
        // The scan lets nobody in before it has come to the port.
        turns.scan(Some(0));
        assert!(!turns.may_reset(7));
        turns.scan(Some(7));
        assert!(turns.may_reset(7) && !turns.may_reset(8));
        turns.scan(None);
        turns.reset(7);
        // Its own port can be reset again, for another try.
        assert!(turns.may_reset(7) && !turns.may_reset(8) && !turns.is_free());
        assert!(turns.is_waiting(7) && !turns.is_waiting(8));
        let mut other = PortState::Debounce(5);
        other.wait_for_turn(4);
        assert!(matches!(other, PortState::Debounce(5)));
        other.wait_for_turn(5);
        assert_eq!(other.observe(2, attached, 5), Action::None);
        turns.done(7);
        assert!(turns.may_reset(8) && turns.is_free());
        assert_eq!(
            other.observe(2, attached, 5 + TURN_NS),
            Action::Reset(PORT_POWER | RESET)
        );
        turns.hub = true;
        assert!(!turns.may_reset(8));
        // The last port has a bit of its own.
        turns.reset(MAX_PORTS);
        turns.done(1);
        assert!(!turns.is_free());
    }

    #[test]
    fn a_port_is_turned_off_and_nothing_else() {
        let up = CONNECTED | ENABLED | PORT_POWER;
        // The change flags are cleared by writing them, so they are not.
        assert_eq!(disable_write(up | CHANGE_FLAGS), Some(PORT_POWER | ENABLED));
        assert_eq!(disable_write(CONNECTED | PORT_POWER), None);
    }

    #[test]
    fn a_device_can_start_over() {
        let up = PORT_POWER | CONNECTED | ENABLED;
        for (major, strobe, change) in
            [(2, RESET, RESET_CHANGE), (3, WARM_RESET, WARM_RESET_CHANGE)]
        {
            let mut port = PortState::Ready;
            // Enabled is not written back: that would turn the port off.
            assert_eq!(
                port.start_over(major, up, 5),
                Action::Reset(PORT_POWER | strobe)
            );
            // It does not count as ready before the reset has ended, also when it still looks so.
            assert_eq!(port.observe(major, up, 6), Action::None);
            assert!(!matches!(port, PortState::Ready));
            assert_eq!(port.observe(major, up | change, 7), Action::ResetComplete);
            port.observe(major, up, 7 + RESET_RECOVERY_NS);
            assert!(matches!(port, PortState::Ready));
        }
        // Nothing to reset, or it is under way already.
        let mut port = PortState::Ready;
        assert_eq!(port.start_over(2, PORT_POWER, 0), Action::None);
        let mut port = PortState::Debounce(9);
        assert_eq!(port.start_over(2, up, 0), Action::None);
        assert!(matches!(port, PortState::Debounce(9)));
    }

    #[test]
    fn reads_port_changes_raised_during_acknowledgement() {
        let mut status = PORT_POWER | CONNECTED | RESET_CHANGE;
        let mut writes = 0;
        let drained = drain_status(|write| {
            if let Some(write) = write {
                status &= !(write & CHANGE_FLAGS);
                writes += 1;
                if writes == 1 {
                    status = PORT_POWER | CONNECTION_CHANGE;
                }
            }
            status
        });
        assert_eq!(writes, 2);
        assert_eq!(drained, Ok(PORT_POWER | RESET_CHANGE | CONNECTION_CHANGE));
        assert!(drain_status(|_| CONNECTION_CHANGE).is_err());
    }

    #[test]
    fn usb2_debounces_and_accepts_polled_reset_completion() {
        let mut state = PortState::Detached;
        let connected = CONNECTED | PORT_POWER;
        let attached = 500_000_000;
        assert_eq!(state.observe(2, 0, 0), Action::None);
        assert_eq!(state.deadline(), None);
        assert_eq!(state.observe(2, connected, attached), Action::None);
        assert_eq!(state.deadline(), Some(attached + DEBOUNCE_NS));
        assert_eq!(
            state.observe(2, connected | CONNECTION_CHANGE, attached + DEBOUNCE_NS - 1),
            Action::None
        );
        assert_eq!(
            state.observe(2, connected, attached + DEBOUNCE_NS),
            Action::None
        );
        let reset = attached + 2 * DEBOUNCE_NS - 1;
        assert_eq!(
            state.observe(2, connected, reset),
            Action::Reset(PORT_POWER | RESET)
        );
        let complete = connected | ENABLED | RESET_CHANGE;
        // A timer samples PRC at the deadline, before the queued PSC.
        let finished = reset + RESET_TIMEOUT_NS;
        assert_eq!(state.observe(2, complete, finished), Action::ResetComplete);
        let ready_at = finished + RESET_RECOVERY_NS;
        assert_eq!(state.deadline(), Some(ready_at));
        assert_eq!(
            state.observe(2, connected | ENABLED, ready_at - 1),
            Action::None
        );
        assert!(matches!(state, PortState::Recover(_)));
        assert!(state.recovery_pending());
        assert_eq!(
            state.observe(2, connected | ENABLED, ready_at),
            Action::None
        );
        assert!(matches!(state, PortState::Ready));
        assert!(!state.recovery_pending());
        assert_eq!(state.observe(2, 0, ready_at + 1), Action::None);
        assert!(matches!(state, PortState::Detached));
    }

    #[test]
    fn usb3_accepts_trained_link_or_warm_resets_once() {
        let mut state = PortState::Detached;
        let connected = CONNECTED | PORT_POWER;
        assert_eq!(state.observe(3, connected | ENABLED, 0), Action::Ready);
        let mut state = PortState::Detached;
        assert_eq!(state.observe(3, connected, 0), Action::None);
        assert_eq!(
            state.observe(3, connected, DEBOUNCE_NS),
            Action::Reset(PORT_POWER | WARM_RESET)
        );
        let mut completed = state;
        assert_eq!(
            completed.observe(3, connected | ENABLED | WARM_RESET_CHANGE, DEBOUNCE_NS + 1),
            Action::ResetComplete
        );
        assert_eq!(
            state.observe(3, connected, DEBOUNCE_NS + RESET_TIMEOUT_NS),
            Action::Timeout
        );
        assert_eq!(state.observe(3, connected, u64::MAX), Action::None);
        assert_eq!(
            acknowledge(connected | ENABLED | CONNECTION_CHANGE),
            Some(PORT_POWER | CONNECTION_CHANGE)
        );
    }

    #[test]
    fn maps_protocol_ranges_and_rejects_bad_chains() {
        let table = [
            0x0200_0402,
            USB_PROTOCOL_NAME,
            0x0203,
            0,
            0x0300_0002,
            USB_PROTOCOL_NAME,
            0x0201,
            0,
        ];
        let read = |offset| {
            table
                .get(((offset - 0x100) / 4) as usize)
                .copied()
                .ok_or("out of range")
        };
        let result = protocols(0x100, 4, read).unwrap();
        assert_eq!(
            [
                result[0].major,
                result[1].major,
                result[2].major,
                result[3].major
            ],
            [3, 3, 2, 2]
        );
        let with_slot_type = |offset| if offset == 0x11c { Ok(7) } else { read(offset) };
        assert_eq!(protocols(0x100, 4, with_slot_type).unwrap()[0].slot_type, 7);
        assert!(protocols(0x100, 3, read).is_err());
        // Ports past MAX_PORTS are validated but not tracked.
        let wide = |offset| {
            Ok(match offset {
                0x100 => 0x0200_0002,
                0x104 => USB_PROTOCOL_NAME,
                0x108 => 0x0000_603d, // Ports 61..=156.
                _ => 0,
            })
        };
        let result = protocols(0x100, 200, wide).unwrap();
        assert_eq!(result[59].major, 0);
        assert_eq!(result[60].major, 2);
        assert_eq!(result[MAX_PORTS - 1].major, 2);
        assert!(protocols(0x100, 100, wide).is_err());
        let overlap = |offset| {
            if offset == 0x118 {
                Ok(0x0202)
            } else {
                read(offset)
            }
        };
        assert!(protocols(0x100, 4, overlap).is_err());
        assert!(protocols(0x100, 4, |_| Ok(0x0101)).is_err());
        assert!(protocols(0x100, 4, |_| Ok(0x0200_0102)).is_err());
    }
}

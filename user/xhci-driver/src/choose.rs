// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of the USB disks the system may use as its own (docs/STORAGE_DRIVERS.md "USB disks"). The
//! kernel says in the driver's argument what to look for, and the driver compares 16 bytes at fixed
//! places of the partition table with it. It interprets nothing else on a disk: that is the
//! partition server's work, which has no DMA. Pure, tested on the host.

pub type Guid = [u8; 16];

/// What the kernel wants a USB disk for: the rest of the `keyboard` argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// `disk=serve has=<guid>`: the disk with the partition that Toren was started from.
    Running(Guid),
    /// `disk=install not=<guid>`: the only disk apart from the one with this identity, which is the
    /// stick that the installer was started from. Zero: that is not known.
    Install(Guid),
    /// `disk=install is=<guid>`: that stick itself, and no other disk.
    Stick(Guid),
}

pub fn wanted(args: &str) -> Option<Wanted> {
    let (mode, guid) = args.split_once(' ')?;
    let (key, digits) = guid.split_once('=')?;
    if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let guid = u128::from_str_radix(digits, 16).ok()?.to_be_bytes();
    match (mode, key) {
        ("disk=serve", "has") if guid != [0; 16] => Some(Wanted::Running(guid)),
        ("disk=install", "not") => Some(Wanted::Install(guid)),
        ("disk=install", "is") if guid != [0; 16] => Some(Wanted::Stick(guid)),
        _ => None,
    }
}

/// How much of a disk's start [`fits`] looks at: the table of a disk with either block size.
pub const HEAD: usize = 64 * 1024;
const IDENTITY: usize = 56;
const ENTRIES: usize = 128;
const ENTRY: usize = 128;
const UNIQUE: usize = 16;

/// Whether the disk that starts with `head`, in blocks of `block` bytes, may be the wanted one.
pub fn fits(wanted: Wanted, head: &[u8], block: usize) -> bool {
    let is = |at: usize, guid: &Guid| head.get(at..at + 16) == Some(guid);
    match wanted {
        Wanted::Running(guid) => (0..ENTRIES).any(|n| is(2 * block + n * ENTRY + UNIQUE, &guid)),
        // The stick has an image for blocks of 512 bytes, whatever its own are.
        Wanted::Install(guid) => guid == [0; 16] || !is(512 + IDENTITY, &guid),
        Wanted::Stick(guid) => is(512 + IDENTITY, &guid),
    }
}

/// What to do with the disks looked at so far.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// Use the disk with this number.
    Use(usize),
    Wait,
    /// None came in time.
    Nothing,
    /// This many, and it would be a guess which one is meant.
    TooMany(usize),
}

/// `fitting` has the numbers of the disks that fit, as bits. `settled`: every disk that was there
/// from the start has been looked at. `late`: there is no more time to wait.
pub fn choose(fitting: u32, settled: bool, late: bool) -> Choice {
    match fitting.count_ones() {
        _ if !settled => Choice::Wait,
        0 if !late => Choice::Wait,
        0 => Choice::Nothing,
        1 => Choice::Use(fitting.trailing_zeros() as usize),
        many => Choice::TooMany(many as usize),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUID: Guid = *b"0123456789abcdef";
    const HEX: &str = "30313233343536373839616263646566";

    #[test]
    fn arguments() {
        let of = |mode: &str| wanted(&format!("{mode}={HEX}"));
        assert_eq!(of("disk=serve has"), Some(Wanted::Running(GUID)));
        assert_eq!(of("disk=install not"), Some(Wanted::Install(GUID)));
        assert_eq!(of("disk=install is"), Some(Wanted::Stick(GUID)));
        assert_eq!(of("disk=serve is"), None);
        assert_eq!(wanted(&format!("disk=install is={:032}", 0)), None);
        assert_eq!(of("disk=serve not"), None);
        assert_eq!(of("disk=install has"), None);
        assert_eq!(wanted(&format!("disk=serve has={:032}", 0)), None);
        assert_eq!(
            wanted(&format!("disk=install not={:032}", 0)),
            Some(Wanted::Install([0; 16]))
        );
        for bad in ["", "disk=serve", "disk=serve has=", "disk=serve has=+1"] {
            assert_eq!(wanted(bad), None, "{bad}");
        }
        let signed = format!("disk=install not=+{}", &HEX[1..]);
        assert_eq!(wanted(&signed), None);
    }

    #[test]
    fn the_disk_that_toren_was_started_from() {
        for block in [512, 4096] {
            for entry in [0, 3, 127] {
                let mut head = vec![0u8; HEAD];
                let at = 2 * block + entry * 128 + 16;
                head[at..at + 16].copy_from_slice(&GUID);
                assert!(fits(Wanted::Running(GUID), &head, block));
                assert!(!fits(Wanted::Running([7; 16]), &head, block));
                // The type of a partition is not its identity.
                head.rotate_left(16);
                assert!(!fits(Wanted::Running(GUID), &head, block));
            }
        }
        assert!(!fits(Wanted::Running(GUID), &[], 512));
    }

    #[test]
    fn the_stick_that_the_installer_came_from_is_left_alone() {
        let mut head = vec![0u8; HEAD];
        head[568..584].copy_from_slice(&GUID);
        assert!(!fits(Wanted::Install(GUID), &head, 512));
        assert!(!fits(Wanted::Install(GUID), &head, 4096));
        // Set up on the stick itself, it is the other way round.
        assert!(fits(Wanted::Stick(GUID), &head, 512));
        assert!(!fits(Wanted::Stick([1; 16]), &head, 512));
        assert!(!fits(Wanted::Stick(GUID), &vec![0; HEAD], 512));
        assert!(!fits(Wanted::Stick(GUID), &[], 512));
        assert!(fits(Wanted::Install([1; 16]), &head, 512));
        // An empty disk fits also when the stick is not known.
        assert!(fits(Wanted::Install([0; 16]), &vec![0; HEAD], 512));
    }

    #[test]
    fn never_a_guess() {
        assert_eq!(choose(0b100, true, false), Choice::Use(2));
        assert_eq!(choose(0b100, false, false), Choice::Wait);
        assert_eq!(choose(0b101, true, false), Choice::TooMany(2));
        assert_eq!(choose(0, true, false), Choice::Wait);
        assert_eq!(choose(0, true, true), Choice::Nothing);
    }
}

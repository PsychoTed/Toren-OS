// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where Toren goes on the disk (docs/INSTALLER.md, "Install modes"): the whole disk or a part of
//! it with a new partition table (mode A), or free space beside the partitions that are there
//! (mode B). The partition server finds the free space and guards everything outside it.

use super::*;
use crate::blockproto::{
    PLACE, SPACE, SPACE_FINISH, SPACE_FULL, SPACE_INSTALLED, SPACE_NOT_INTACT, SPACE_REPLY,
    SPACE_ROOM, SPACE_SMALL,
};
use crate::boot_slots::Numbers;
use crate::gpt::Range;
use core::sync::atomic::Ordering;

/// After an installation beside another system, which is the one that starts until then.
pub const NEXT_STEP: &str = "One step is left, or the computer goes on starting the other system: leave the stick in, restart \
     from it, and choose \"Start Toren OS from the disk\" in its menu (UEFI, Secure Boot off).";

const GIB: u64 = 1 << 30;
/// With less than this there is nothing to share, and all of it is taken without a question.
const SHARED_FROM: u64 = 4 * GIB;

/// What the partition server says of the space beside other partitions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Room(Room),
    /// Another installation only lacks the last write.
    Finish,
    /// No room, and why (`SPACE_*`).
    None(u32),
    /// The disk has nothing to be beside.
    Empty,
}

/// The largest free space.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// The checksum of the partition table that was looked at.
    crc: u32,
    area: Range,
    /// The numbers that the start partition and the system slots will have.
    numbers: (u8, Numbers),
}

/// `empty`: do not look, everything on the disk goes.
pub fn look(block: Handle, empty: bool) -> Result<Space, &'static str> {
    const WHY: &str = "the disk driver does not answer";
    if empty {
        return Ok(Space::Empty);
    }
    let mut out = [0u8; SPACE_REPLY];
    let len = call(&Endpoint(block), SPACE, &[], None, &mut out).map_err(|_| WHY)?;
    if len != SPACE_REPLY {
        return Err(WHY);
    }
    Ok(match u32_at(&out, 0) {
        SPACE_ROOM => {
            // The free places with the lowest numbers, of a table with at most 128 used ones.
            let number = |at| u8::try_from(u32_at(&out, at)).map_err(|_| WHY);
            Space::Room(Room {
                crc: u32_at(&out, 4),
                area: (u64_at(&out, 8), u64_at(&out, 16)),
                numbers: (number(24)?, [number(32)?, number(36)?]),
            })
        }
        SPACE_FINISH => Space::Finish,
        why => Space::None(why),
    })
}

impl Space {
    /// As the window hears it.
    pub fn shown(&self) -> toren_setup::Room {
        use toren_setup::Room as Shown;
        match self {
            Space::Room(_) => Shown::Free,
            Space::Finish => Shown::CutOff,
            Space::Empty => Shown::Empty,
            Space::None(why) => match *why {
                SPACE_INSTALLED => Shown::Installed,
                SPACE_NOT_INTACT => Shown::Damaged,
                SPACE_FULL => Shown::Full,
                SPACE_SMALL => Shown::Small,
                _ => Shown::NoTable,
            },
        }
    }
}

impl Room {
    /// What `install` without a code says about a disk with room.
    pub fn explain(&self, disk: &Disk, expected: &str) {
        say!(
            "\nThere is {} of free space on this disk. After the code you choose: install beside \
             what is there, which changes no partition, or erase the whole disk. You also choose how \
             much Toren gets. Before anything is written you see the whole plan.\n",
            Size(bytes(disk, self.area))
        );
        encryption_note();
        say!(
            "To make partitions first: `install partitions`.\nTo install Toren OS on {} ({}), type this code (valid until restart):\n    install \
             {}\n",
            disk.name(),
            Size(disk.bytes()),
            disks::Command(expected)
        );
    }
}

fn bytes(disk: &Disk, area: Range) -> u64 {
    (area.1 + 1 - area.0).saturating_mul(disk.sector_size)
}

/// Why Toren cannot be beside what is on the disk.
pub fn explain_no_room(space: &Space) {
    let Space::None(why) = space else {
        return;
    };
    say!(
        "\nToren cannot be installed beside what is on this disk: {}.\n",
        match *why {
            SPACE_INSTALLED =>
                "it has Toren already. To keep your files and only renew the system, restart and \
                 choose \"Update Toren OS\"",
            SPACE_NOT_INTACT =>
                "its partition table is damaged, and the installer does not repair the table of \
                 another system",
            SPACE_FULL => "its partition table has no places left",
            SPACE_SMALL =>
                "at least 1.6 GiB of free space in one piece is needed. Windows can make its own \
                 partition smaller (Disk Management, Shrink Volume)",
            _ => "it has no GPT, the kind of partition table that Toren starts from",
        }
    );
}

/// Whether to ask how much of these sectors Toren should have.
pub fn worth_asking(disk: &Disk, first: u64, last: u64) -> bool {
    bytes(disk, (first, last)) >= SHARED_FROM
}

/// The size of the swap partition when Toren gets these sectors, in MiB. None on a USB disk, which can be pulled out, or a
/// memory card, which is slow and wears out.
pub fn swap_mib(disk: &Disk, area: Range) -> u32 {
    if USB_DISK.load(Ordering::Acquire) || disk.driver == "sdhci" {
        return 0;
    }
    let memory = u64::from(MEMORY_MIB.load(Ordering::Acquire)) << 20;
    (gpt::swap_bytes(memory, bytes(disk, area)) >> 20) as u32
}

/// The layout on the whole disk with its swap partition, as `Place::take` orders it.
pub fn with_swap(disk: &Disk, all: gpt::Layout) -> gpt::Layout {
    let swap = swap_mib(disk, (all.esp.0, all.last()));
    all.with_swap(disk.sector_size, u64::from(swap) << 20)
}

/// What was chosen.
pub struct Place {
    /// Beside other partitions, in this space; `None`: a new partition table.
    pub room: Option<Room>,
    /// Toren's part.
    area: Range,
    /// There was something to choose, so the plan is shown and confirmed.
    pub asked: bool,
}

/// The questions about the place. `all` is the layout on the whole disk.
pub fn ask(
    console: &Console,
    disk: &Disk,
    space: &Space,
    all: &gpt::Layout,
    stick: bool,
) -> Result<Place, Stop> {
    // The disk itself was a choice.
    let mut asked = disks::several();
    let mut room = None;
    if let Space::Room(found) = space {
        asked = true;
        let sizes = (Size(bytes(disk, found.area)), Size(disk.bytes()));
        let text = |size: Size| {
            let mut text = String::new();
            let _ = write!(text, "{size}");
            text
        };
        if ask::choose_place(console, &text(sizes.0), &text(sizes.1))? {
            room = Some(*found);
        }
    }
    let mut area = room.map_or((all.esp.0, all.toren.1), |room| room.area);
    if !stick && worth_asking(disk, area.0, area.1) {
        asked = true;
        if let Some(gib) = ask::choose_size(console, bytes(disk, area) / GIB)? {
            // At most what there is, so inside the area.
            area.1 = area.0 + gib * GIB / disk.sector_size - 1;
        }
    }
    Ok(Place { room, area, asked })
}

impl Place {
    /// What the window's plan has: this part of a free space, on a disk with a partition table.
    pub fn at(block: Handle, area: Range) -> Result<Self, &'static str> {
        let Space::Room(room) = look(block, false)? else {
            return Err("there is no room for Toren on the disk");
        };
        Ok(Self {
            room: Some(room),
            area,
            asked: true,
        })
    }

    /// The plan, for the screen.
    pub fn plan(&self, disk: &Disk, encrypted: bool) -> String {
        let mut text = String::new();
        let _ = writeln!(
            text,
            "  {}: {} ({})",
            disks::Heading,
            disk.name(),
            Size(disk.bytes())
        );
        let _ = writeln!(
            text,
            "  Created: Toren OS, {}, {}",
            Size(bytes(disk, self.area)),
            if encrypted {
                "encrypted"
            } else {
                "not encrypted"
            }
        );
        if let Some(swap) = self.layout(disk).and_then(|layout| layout.swap) {
            let _ = writeln!(
                text,
                "  Of that, for swapping when the memory is full: {} (always encrypted)",
                Size(bytes(disk, swap))
            );
        }
        let _ = match (self.room, disk.partitions) {
            (Some(_), n) => writeln!(
                text,
                "  Not changed: the {n} partition(s) that are on the disk\n  Erased: nothing"
            ),
            (None, 0) => writeln!(text, "  Erased: the disk, which has no partitions"),
            (None, n) => writeln!(
                text,
                "  \x1b[91mErased: all {n} partition(s) on the disk and everything in them\x1b[0m"
            ),
        };
        text
    }

    /// Step 1 of the write order: from here on the partition server takes the new partitions'
    /// contents.
    pub fn take(&self, block: Handle, disk: &Disk) -> Result<(), &'static str> {
        let mut payload = [0u8; 24];
        if let Some(room) = self.room {
            say!("installer: 1/5 taking the free space\n");
            payload[..8].copy_from_slice(&self.area.1.to_le_bytes());
            payload[8..12].copy_from_slice(&room.crc.to_le_bytes());
            payload[12..16].copy_from_slice(&swap_mib(disk, self.area).to_le_bytes());
            payload[16..].copy_from_slice(&self.area.0.to_le_bytes());
            return request(block, PLACE, &payload);
        }
        say!("installer: 1/5 erasing the partition table\n");
        payload[..8].copy_from_slice(&disk.sectors.to_le_bytes());
        payload[8..16].copy_from_slice(&self.area.1.to_le_bytes());
        payload[16..].copy_from_slice(&u64::from(swap_mib(disk, self.area)).to_le_bytes());
        request(block, ERASE, &payload)
    }

    /// The numbers that the start partition and the system slots get.
    pub fn numbers(&self) -> (u8, Numbers) {
        self.room.map_or((1, USUAL_NUMBERS), |room| room.numbers)
    }

    /// The layout in Toren's part, with its swap partition.
    fn layout(&self, disk: &Disk) -> Option<gpt::Layout> {
        let swap = u64::from(swap_mib(disk, self.area)) << 20;
        Some(gpt::layout_in(disk.sector_size, self.area)?.with_swap(disk.sector_size, swap))
    }

    /// How many partitions the disk has afterwards.
    pub fn partitions(&self, disk: &Disk) -> u32 {
        let swap = self
            .layout(disk)
            .is_some_and(|layout| layout.swap.is_some());
        4 + u32::from(swap) + self.room.map_or(0, |_| disk.partitions)
    }
}

/// `install` on a disk where an earlier installation beside another system was cut off between the
/// two copies of the partition table. Everything else of it is complete.
pub fn finish_cut_off(block: Handle, disk: &Disk, expected: &str, typed: &str) -> u32 {
    if typed.is_empty() {
        say!(
            "\nAn installation of Toren OS beside what is on this disk was cut off at its last step: \
             only one of the partition table's two copies has the new partitions. The installation \
             is complete otherwise, with the password and the recovery key that were chosen then.\n\
             To finish it on {} ({}), type this code (valid until restart):\n    install \
             {}\n",
            disk.name(),
            Size(disk.bytes()),
            disks::Command(expected)
        );
        return 0;
    }
    if !confirmed(typed, expected) {
        say!("installer: \"{typed}\" is not the code that `install` shows: nothing was written\n");
        return 2;
    }
    match request(block, TABLE, &[]).and_then(|()| {
        describe(block, true)
            .map(|_| ())
            .map_err(|_| "the disk driver does not answer")
    }) {
        Ok(()) => {
            say!("installer: done. The installation is finished. {NEXT_STEP}\n");
            0
        }
        Err(why) => {
            say!("installer: FAIL {why}. Run `install` again.\n");
            1
        }
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pure AHCI logic: register offsets, the DMA page layout, command FISes and
//! IDENTIFY DEVICE parsing (AHCI 1.3.1, ACS-3). No device access here, so it
//! is unit-tested on the host.

pub const PAGE: u64 = 4096;

// Generic host control (AHCI 1.3.1, 3.1).
pub const CAP: u64 = 0x00;
pub const GHC: u64 = 0x04;
pub const IS: u64 = 0x08;
pub const PI: u64 = 0x0c;
pub const CAP_S64A: u32 = 1 << 31;
pub const CAP_SSS: u32 = 1 << 27;
pub const GHC_IE: u32 = 1 << 1;
pub const GHC_AE: u32 = 1 << 31;

// Port registers (3.3), at 0x100 + 0x80 * port.
pub const PORTS: u64 = 0x100;
pub const PORT_SIZE: u64 = 0x80;
pub const MAX_PORTS: u32 = 32;
pub const P_CLB: u64 = 0x00;
pub const P_CLBU: u64 = 0x04;
pub const P_FB: u64 = 0x08;
pub const P_FBU: u64 = 0x0c;
pub const P_IS: u64 = 0x10;
pub const P_IE: u64 = 0x14;
pub const P_CMD: u64 = 0x18;
pub const P_TFD: u64 = 0x20;
pub const P_SIG: u64 = 0x24;
pub const P_SSTS: u64 = 0x28;
pub const P_SERR: u64 = 0x30;
pub const P_CI: u64 = 0x38;

pub const CMD_ST: u32 = 1;
pub const CMD_SUD: u32 = 1 << 1;
pub const CMD_POD: u32 = 1 << 2;
pub const CMD_FRE: u32 = 1 << 4;
pub const CMD_FR: u32 = 1 << 14;
pub const CMD_CR: u32 = 1 << 15;

/// Completion and error interrupts: D2H register, PIO setup, DMA setup, set
/// device bits; and the fatal and non-fatal error bits (3.3.5).
pub const IS_DONE: u32 = 0xf;
/// The disk answered a command with an error.
pub const IS_TASK_FILE: u32 = 1 << 30;
pub const IS_ERRORS: u32 = (1 << 30) | (1 << 29) | (1 << 28) | (1 << 27) | (1 << 26) | (1 << 24);

pub const TFD_ERR: u32 = 1;
/// The error register's bit 7: the cable spoiled the data, which says nothing about the sector.
pub const TFD_ICRC: u32 = 1 << 15;
pub const TFD_DRQ: u32 = 1 << 3;
pub const TFD_BSY: u32 = 1 << 7;

pub const SIG_ATA: u32 = 0x0000_0101;
pub const SIG_ATAPI: u32 = 0xeb14_0101;

pub const ATA_IDENTIFY: u8 = 0xec;
pub const ATA_READ_DMA_EXT: u8 = 0x25;
pub const ATA_WRITE_DMA_EXT: u8 = 0x35;
pub const ATA_FLUSH_CACHE: u8 = 0xe7;
pub const ATA_FLUSH_CACHE_EXT: u8 = 0xea;

/// The disks that are served at most.
pub const DISKS_MAX: usize = 8;

/// One DMA allocation of `DMA_PAGES`: a page for each disk, with its port's
/// command list (1 KiB aligned), received-FIS area (256 bytes aligned) and one
/// command table (128 bytes aligned) with its single PRDT entry; the rest is
/// the bounce buffer, which the disks share (one command at a time).
pub const DMA_PAGES: u64 = 64;
pub const COMMAND_LIST: u64 = 0;
pub const RECEIVED_FIS: u64 = 0x400;
pub const COMMAND_TABLE: u64 = 0x800;
pub const PRDT: u64 = COMMAND_TABLE + 0x80;
pub const DATA: u64 = DISKS_MAX as u64 * PAGE;
pub const DATA_BYTES: u64 = DMA_PAGES * PAGE - DATA;
/// The longest request that a client is asked to send. Measured on an Ivy Bridge laptop under KVM, 384 MiB read from
/// start to end: 38 MB/s with 64 KiB and no work in the background, 40-50 with 128 KiB and 28-29 with 448 KiB. All the
/// bytes pass through the processor's caches several times, and its second level holds 256 KiB.
pub const MOST_BYTES: u64 = 0x2_0000;
const _: () = assert!(MOST_BYTES <= DATA_BYTES);

const _: () = assert!(COMMAND_LIST.is_multiple_of(1024) && COMMAND_LIST + 32 <= RECEIVED_FIS);
const _: () = assert!(RECEIVED_FIS.is_multiple_of(256) && RECEIVED_FIS + 256 <= COMMAND_TABLE);
const _: () = assert!(COMMAND_TABLE.is_multiple_of(128) && PRDT + 16 <= PAGE);

/// Where the ABAR lies in its mapped page, and how many bytes of it are
/// mapped, from the BAR5 register. An ABAR of 4 KiB or more starts the page;
/// a smaller one (2 KiB on many Intel chipsets) may start halfway into it.
pub fn abar_window(bar5: u32) -> (u64, u64) {
    let offset = u64::from(bar5 & 0xffff_fff0) % PAGE;
    (offset, PAGE - offset)
}

pub fn port_base(port: u32) -> u64 {
    PORTS + PORT_SIZE * u64::from(port)
}

/// The ports to use: implemented (`PI`) and within the ABAR that is mapped.
///
/// `CAP.NP` is how many ports the HBA has, not the highest port number: PI
/// may be sparse beyond it (AMD 1022:7901 reports NP 4 with PI 0x33, and NP 2
/// with PI 0x0c; DOS-216). As Linux `ahci_save_initial_config`, PI is ignored
/// only when it names more ports than NP, and the first NP ports are used.
pub fn ports(cap: u32, pi: u32, abar_bytes: u64) -> impl Iterator<Item = u32> {
    let count = (cap & 0x1f) + 1;
    let map = if pi.count_ones() > count {
        u32::MAX >> (32 - count)
    } else {
        pi
    };
    (0..MAX_PORTS)
        .filter(move |&port| map & (1 << port) != 0 && port_base(port) + PORT_SIZE <= abar_bytes)
}

/// What a port has after link setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attached {
    /// `PxSSTS.DET` is not 3: no device or no link.
    Empty,
    Ata,
    Atapi,
    /// A port multiplier, enclosure bridge or unknown signature.
    Other(u32),
}

pub fn attached(ssts: u32, sig: u32) -> Attached {
    if ssts & 0xf != 3 {
        Attached::Empty
    } else if sig == SIG_ATA {
        Attached::Ata
    } else if sig == SIG_ATAPI {
        Attached::Atapi
    } else {
        Attached::Other(sig)
    }
}

/// The first dword of a command header: FIS length 5 dwords, write flag,
/// clear busy on R_OK off, PRDT length.
pub fn command_header(write: bool, prdt_entries: u16) -> u32 {
    5 | if write { 1 << 6 } else { 0 } | (u32::from(prdt_entries) << 16)
}

/// A host-to-device register FIS (20 bytes) for a 48-bit command.
pub fn h2d_fis(command: u8, lba: u64, count: u16) -> [u8; 20] {
    let mut fis = [0u8; 20];
    fis[0] = 0x27;
    fis[1] = 0x80;
    fis[2] = command;
    fis[4] = lba as u8;
    fis[5] = (lba >> 8) as u8;
    fis[6] = (lba >> 16) as u8;
    // LBA mode, except for IDENTIFY, which takes no address.
    fis[7] = if command == ATA_IDENTIFY { 0 } else { 0x40 };
    fis[8] = (lba >> 24) as u8;
    fis[9] = (lba >> 32) as u8;
    fis[10] = (lba >> 40) as u8;
    fis[12] = count as u8;
    fis[13] = (count >> 8) as u8;
    fis
}

/// The PRDT entry's last dword: byte count minus one (even, at most 4 MiB).
pub fn prd_count(bytes: u64) -> Option<u32> {
    (bytes > 0 && bytes.is_multiple_of(2) && bytes <= 4 << 20).then(|| (bytes - 1) as u32)
}

/// The disk as IDENTIFY DEVICE describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub model: [u8; 40],
    pub serial: [u8; 20],
    pub sectors: u64,
    pub sector_size: u64,
    pub physical_sector_size: u64,
    pub flush_ext: bool,
}

impl Identity {
    pub fn model(&self) -> &str {
        ata_text(&self.model)
    }
    pub fn serial(&self) -> &str {
        ata_text(&self.serial)
    }
}

fn ata_text(bytes: &[u8]) -> &str {
    let text = core::str::from_utf8(bytes).unwrap_or("?");
    text.trim_matches(|c: char| c == ' ' || c == '\0')
}

/// ATA strings hold two characters per word, high byte first. NUL bytes
/// become spaces, other bytes that are not printable ASCII `?`.
fn ata_string<const N: usize>(words: &[u16]) -> [u8; N] {
    let mut out = [b' '; N];
    for (index, word) in words.iter().take(N / 2).enumerate() {
        for (half, byte) in [(word >> 8) as u8, *word as u8].into_iter().enumerate() {
            out[2 * index + half] = match byte {
                0 => b' ',
                0x20..0x7f => byte,
                _ => b'?',
            };
        }
    }
    out
}

/// Parse IDENTIFY DEVICE data (256 little-endian words). Requires an ATA
/// device with 48-bit LBA and a logical sector size of 512 or 4096 bytes.
pub fn parse_identify(data: &[u8; 512]) -> Result<Identity, &'static str> {
    let mut words = [0u16; 256];
    for (index, word) in words.iter_mut().enumerate() {
        *word = u16::from_le_bytes([data[2 * index], data[2 * index + 1]]);
    }
    if words[0] & 0x8000 != 0 {
        return Err("not an ATA device");
    }
    // Integrity word: when the signature 0xa5 is present, all bytes sum to 0.
    if words[255] & 0xff == 0xa5 && data.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) != 0 {
        return Err("IDENTIFY checksum mismatch");
    }
    if words[49] & (1 << 9) == 0 || words[83] & (1 << 10) == 0 || words[86] & (1 << 10) == 0 {
        return Err("disk lacks 48-bit LBA");
    }
    let sectors = (0..4).fold(0u64, |acc, i| acc | (u64::from(words[100 + i]) << (16 * i)));
    if sectors == 0 {
        return Err("disk reports no sectors");
    }
    let mut sector_size = 512;
    let mut physical_sector_size = 512;
    // Word 106 is valid when bit 14 is set and bit 15 clear.
    if words[106] & 0xc000 == 0x4000 {
        if words[106] & (1 << 12) != 0 {
            sector_size = 2 * (u64::from(words[117]) | (u64::from(words[118]) << 16));
        }
        physical_sector_size = sector_size << (words[106] & 0xf);
        if words[106] & (1 << 13) == 0 {
            physical_sector_size = sector_size;
        }
    }
    if sector_size != 512 && sector_size != 4096 {
        return Err("unsupported logical sector size");
    }
    Ok(Identity {
        model: ata_string(&words[27..47]),
        serial: ata_string(&words[10..20]),
        sectors,
        sector_size,
        physical_sector_size,
        flush_ext: words[83] & (1 << 13) != 0,
    })
}

/// `count` sectors from `sector` lie on a disk of `capacity` sectors.
pub fn check_request(capacity: u64, sector: u64, count: u64) -> Result<(), &'static str> {
    match sector.checked_add(count) {
        Some(end) if count > 0 && end <= capacity => Ok(()),
        _ => Err("request beyond disk end"),
    }
}

/// The self-test's write pattern, as in `virtio-blk-driver` (tests/run.sh
/// checks it on the image file).
pub fn pattern(sector: u64, index: usize) -> u8 {
    (((sector & 0xff) as u8).wrapping_mul(31)) ^ (index as u8) ^ 0x5a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identify(edit: impl FnOnce(&mut [u16; 256])) -> [u8; 512] {
        let mut words = [0u16; 256];
        words[49] = 1 << 9;
        words[83] = (1 << 10) | (1 << 13);
        words[86] = 1 << 10;
        words[100] = 0x0000;
        words[101] = 0x0002; // 0x20000 sectors = 64 MiB
        let model = b"QEMU HARDDISK                           ";
        for i in 0..20 {
            words[27 + i] = u16::from(model[2 * i]) << 8 | u16::from(model[2 * i + 1]);
        }
        words[10] = u16::from(b'Q') << 8 | u16::from(b'M');
        edit(&mut words);
        let mut data = [0u8; 512];
        for (i, w) in words.iter().enumerate() {
            data[2 * i..2 * i + 2].copy_from_slice(&w.to_le_bytes());
        }
        data
    }

    #[test]
    fn identify_parses_model_size_and_sector_sizes() {
        let id = parse_identify(&identify(|_| {})).unwrap();
        assert_eq!(id.model(), "QEMU HARDDISK");
        assert_eq!(id.serial(), "QM");
        assert_eq!(id.sectors, 0x20000);
        assert_eq!((id.sector_size, id.physical_sector_size), (512, 512));
        assert!(id.flush_ext);
        // 512e: 4 KiB physical sectors.
        let id = parse_identify(&identify(|w| w[106] = 0x6003)).unwrap();
        assert_eq!((id.sector_size, id.physical_sector_size), (512, 4096));
        // 4Kn.
        let id = parse_identify(&identify(|w| {
            w[106] = 0x5000;
            w[117] = 2048;
        }))
        .unwrap();
        assert_eq!((id.sector_size, id.physical_sector_size), (4096, 4096));
        // Word 106 not valid: ignored.
        let id = parse_identify(&identify(|w| w[106] = 0xd000)).unwrap();
        assert_eq!(id.sector_size, 512);
    }

    #[test]
    fn identify_refuses_what_the_driver_cannot_use() {
        assert!(parse_identify(&identify(|w| w[0] = 0x8000)).is_err());
        assert!(parse_identify(&identify(|w| w[86] = 0)).is_err());
        assert!(parse_identify(&identify(|w| w[83] = 0)).is_err());
        assert!(parse_identify(&identify(|w| w[49] = 0)).is_err());
        assert!(parse_identify(&identify(|w| w[101] = 0)).is_err());
        assert!(
            parse_identify(&identify(|w| {
                w[106] = 0x5000;
                w[117] = 1024;
            }))
            .is_err()
        );
        // Bad checksum with the signature present; a correct one passes.
        assert!(parse_identify(&identify(|w| w[255] = 0x00a5)).is_err());
        let mut data = identify(|w| w[255] = 0x00a5);
        let sum = data.iter().fold(0u8, |s, &b| s.wrapping_add(b));
        data[511] = data[511].wrapping_sub(sum);
        assert!(parse_identify(&data).is_ok());
        // Unprintable model bytes are replaced.
        let id = parse_identify(&identify(|w| w[27] = 0x0a41)).unwrap();
        assert!(id.model().starts_with("?A"));
    }

    #[test]
    fn fis_and_command_header_encoding() {
        let fis = h2d_fis(ATA_READ_DMA_EXT, 0x0605_0403_0201, 0x0108);
        assert_eq!(
            fis[..14],
            [0x27, 0x80, 0x25, 0, 1, 2, 3, 0x40, 4, 5, 6, 0, 8, 1]
        );
        assert_eq!(h2d_fis(ATA_IDENTIFY, 0, 0)[7], 0);
        assert_eq!(command_header(false, 1), 0x0001_0005);
        assert_eq!(command_header(true, 1), 0x0001_0045);
        assert_eq!(command_header(false, 0), 5);
        assert_eq!(prd_count(512), Some(511));
        assert_eq!(prd_count(0), None);
        assert_eq!(prd_count(3), None);
        assert_eq!(prd_count((4 << 20) + 2), None);
    }

    #[test]
    fn ports_and_devices() {
        // Six ports, 0, 2 and 5 implemented; the ABAR ends after port 2.
        assert_eq!(ports(5, 0b10_0101, 0x280).collect::<Vec<_>>(), [0, 2]);
        assert_eq!(ports(5, 0b10_0101, 0x1100).collect::<Vec<_>>(), [0, 2, 5]);
        // A PI naming more ports than CAP.NP gives way to the first NP ports.
        assert_eq!(ports(1, 0b111, 0x1100).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(ports(1, 0b1_0101, 0x1100).collect::<Vec<_>>(), [0, 1]);
        // A sparse PI beyond port NP is used (AMD 1022:7901 on an X570, DOS-216).
        assert_eq!(ports(3, 0x33, 0x800).collect::<Vec<_>>(), [0, 1, 4, 5]);
        assert_eq!(ports(1, 0x0c, 0x800).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(attached(0x113, SIG_ATA), Attached::Ata);
        assert_eq!(attached(0x113, SIG_ATAPI), Attached::Atapi);
        assert_eq!(attached(0x1, SIG_ATA), Attached::Empty);
        assert_eq!(attached(3, 0x9669_0101), Attached::Other(0x9669_0101));
        assert_eq!(abar_window(0xfebf_1000), (0, PAGE));
        assert_eq!(abar_window(0xf7d3_a800), (0x800, 0x800));
        // A 2 KiB ABAR in the upper half holds ports 0 to 13.
        assert_eq!(ports(31, u32::MAX, 0x800).count(), 14);
        assert!(check_request(10, 9, 1).is_ok());
        assert!(check_request(10, 9, 2).is_err());
        assert!(check_request(10, 0, 0).is_err());
        assert!(check_request(10, u64::MAX, 2).is_err());
    }
}

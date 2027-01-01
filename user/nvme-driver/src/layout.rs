// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pure NVMe logic: register offsets, the DMA page layout, command and
//! completion encoding, and Identify parsing (NVM Express Base Specification
//! 2.x; NVM Command Set Specification 1.x). No device access here, so it is
//! unit-tested on the host.

pub const PAGE: u64 = 4096;

// Controller registers (Base 3.1.4).
pub const CAP: u64 = 0x00;
pub const VS: u64 = 0x08;
pub const CC: u64 = 0x14;
pub const CSTS: u64 = 0x1c;
pub const AQA: u64 = 0x24;
pub const ASQ: u64 = 0x28;
pub const ACQ: u64 = 0x30;
pub const DOORBELLS: u64 = 0x1000;
/// The driver maps registers and the first doorbells: two pages.
pub const MMIO_BYTES: u64 = 2 * PAGE;

pub const CC_EN: u32 = 1;
/// `CC.SHN`: 01 = normal shutdown notification (Base 3.6.2).
pub const CC_SHN_MASK: u32 = 3 << 14;
pub const CC_SHN_NORMAL: u32 = 1 << 14;
pub const CSTS_RDY: u32 = 1;
pub const CSTS_CFS: u32 = 1 << 1;
/// `CSTS.SHST`: 10 = shutdown processing complete.
pub const CSTS_SHST_MASK: u32 = 3 << 2;
pub const CSTS_SHST_DONE: u32 = 2 << 2;

// Admin commands (Base 5).
pub const ADMIN_CREATE_IO_SQ: u8 = 0x01;
pub const ADMIN_CREATE_IO_CQ: u8 = 0x05;
pub const ADMIN_IDENTIFY: u8 = 0x06;
pub const ADMIN_SET_FEATURES: u8 = 0x09;
pub const FEATURE_QUEUE_COUNT: u32 = 0x07;
pub const CNS_NAMESPACE: u32 = 0x00;
pub const CNS_CONTROLLER: u32 = 0x01;
pub const CNS_ACTIVE_NAMESPACES: u32 = 0x02;

// NVM I/O commands (NVM Command Set 3).
pub const IO_FLUSH: u8 = 0x00;
pub const IO_WRITE: u8 = 0x01;
pub const IO_READ: u8 = 0x02;

pub const ADMIN_QUEUE: u16 = 0;
pub const IO_QUEUE: u16 = 1;
/// Entries per queue, admin and I/O. One command is in flight at a time.
pub const QUEUE_ENTRIES: u16 = 8;
pub const SQ_ENTRY: u64 = 64;
pub const CQ_ENTRY: u64 = 16;

/// One DMA allocation of `DMA_PAGES`: one page each for the admin
/// submission and completion queues, the I/O queues and the PRP lists (one for
/// each command that is under way), then the bounce buffer. Queues are page
/// aligned, as memory page size 4 KiB requires, and no PRP list crosses a page.
pub const ADMIN_SQ: u64 = 0;
pub const ADMIN_CQ: u64 = PAGE;
pub const IO_SQ: u64 = 2 * PAGE;
pub const IO_CQ: u64 = 3 * PAGE;
pub const PRP_LIST: u64 = 4 * PAGE;
pub const DATA: u64 = 5 * PAGE;
/// The longest request of the file service.
pub const DATA_BYTES: u64 = 448 * 1024;
/// The most that one command moves. A longer request is several commands that are
/// under way together, which the disk can work on at the same time.
pub const COMMAND_BYTES: u64 = 112 * 1024;
/// Commands that can be under way: a submission queue is full with one entry less than it has.
pub const COMMANDS: u64 = QUEUE_ENTRIES as u64 - 1;
pub const PRP_LIST_BYTES: u64 = PAGE / QUEUE_ENTRIES as u64;
/// The kernel grants DMA in power-of-two page counts: 117 pages used.
pub const DMA_PAGES: u64 = ((DATA + DATA_BYTES) / PAGE).next_power_of_two();

const _: () =
    assert!(SQ_ENTRY * QUEUE_ENTRIES as u64 <= PAGE && CQ_ENTRY * QUEUE_ENTRIES as u64 <= PAGE);
const _: () = assert!((COMMAND_BYTES / PAGE - 1) * 8 <= PRP_LIST_BYTES);
const _: () = assert!(DMA_PAGES == 128);

/// What the driver needs from `CAP`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Maximum entries per queue (`MQES` + 1).
    pub max_entries: u32,
    /// `CAP.TO`: worst-case time for `CSTS.RDY` to follow `CC.EN`.
    pub ready_timeout_ns: u64,
    pub doorbell_stride: u8,
    /// The NVM command set (`CSS` bit 0).
    pub nvm: bool,
    /// Smallest memory page size, as a power of two.
    pub min_page_shift: u8,
}

pub fn capabilities(low: u32, high: u32) -> Capabilities {
    let cap = (u64::from(high) << 32) | u64::from(low);
    Capabilities {
        max_entries: (cap & 0xffff) as u32 + 1,
        ready_timeout_ns: ((cap >> 24) & 0xff).max(1) * 500_000_000,
        doorbell_stride: ((cap >> 32) & 0xf) as u8,
        nvm: (cap >> 37) & 1 != 0,
        min_page_shift: 12 + ((cap >> 48) & 0xf) as u8,
    }
}

impl Capabilities {
    /// Why this driver cannot use the controller, if it cannot.
    pub fn unusable(&self) -> Option<&'static str> {
        if !self.nvm {
            Some("controller has no NVM command set")
        } else if self.min_page_shift != 12 {
            Some("controller does not support 4 KiB pages")
        } else if self.max_entries < u32::from(QUEUE_ENTRIES) {
            Some("controller queues are too small")
        } else if doorbell(self.doorbell_stride, IO_QUEUE, true) + 4 > MMIO_BYTES {
            Some("doorbell stride too large")
        } else {
            None
        }
    }
}

/// Submission (`completion` false) or completion queue head doorbell of
/// queue `queue`.
pub fn doorbell(stride: u8, queue: u16, completion: bool) -> u64 {
    DOORBELLS + (2 * u64::from(queue) + u64::from(completion)) * (4 << stride)
}

/// `CC` with the controller enabled: I/O completion entries 16 bytes,
/// submission entries 64 bytes, round-robin, 4 KiB pages, NVM command set.
pub fn controller_config() -> u32 {
    (4 << 20) | (6 << 16) | CC_EN
}

/// `AQA`: admin completion and submission queue sizes (0-based).
pub fn admin_queue_attributes() -> u32 {
    let size = u32::from(QUEUE_ENTRIES) - 1;
    (size << 16) | size
}

/// A submission queue entry, as 16 dwords.
pub type Command = [u32; 16];

fn command(opcode: u8, id: u16, namespace: u32) -> Command {
    let mut c = [0u32; 16];
    c[0] = u32::from(opcode) | (u32::from(id) << 16);
    c[1] = namespace;
    c
}

fn with_prps(mut c: Command, prp1: u64, prp2: u64) -> Command {
    c[6] = prp1 as u32;
    c[7] = (prp1 >> 32) as u32;
    c[8] = prp2 as u32;
    c[9] = (prp2 >> 32) as u32;
    c
}

pub fn identify(id: u16, cns: u32, namespace: u32, buffer: u64) -> Command {
    let mut c = with_prps(command(ADMIN_IDENTIFY, id, namespace), buffer, 0);
    c[10] = cns;
    c
}

/// Set Features, Number of Queues: one I/O submission and one completion
/// queue (0-based counts).
pub fn set_queue_count(id: u16) -> Command {
    let mut c = command(ADMIN_SET_FEATURES, id, 0);
    c[10] = FEATURE_QUEUE_COUNT;
    c[11] = 0;
    c
}

/// Create I/O Completion Queue `queue`, physically contiguous, with
/// interrupts on vector 0 when `interrupts`.
pub fn create_io_cq(id: u16, queue: u16, base: u64, interrupts: bool) -> Command {
    let mut c = with_prps(command(ADMIN_CREATE_IO_CQ, id, 0), base, 0);
    c[10] = ((u32::from(QUEUE_ENTRIES) - 1) << 16) | u32::from(queue);
    c[11] = 1 | if interrupts { 1 << 1 } else { 0 };
    c
}

/// Create I/O Submission Queue `queue` on completion queue `cq`, physically
/// contiguous.
pub fn create_io_sq(id: u16, queue: u16, base: u64, cq: u16) -> Command {
    let mut c = with_prps(command(ADMIN_CREATE_IO_SQ, id, 0), base, 0);
    c[10] = ((u32::from(QUEUE_ENTRIES) - 1) << 16) | u32::from(queue);
    c[11] = (u32::from(cq) << 16) | 1;
    c
}

/// The type of a completion's status: media and data integrity errors.
pub const MEDIA_ERROR: u16 = 2;

/// Read or Write `blocks` logical blocks from `lba`.
pub fn read_write(
    id: u16,
    write: bool,
    namespace: u32,
    lba: u64,
    blocks: u16,
    prp1: u64,
    prp2: u64,
) -> Option<Command> {
    if blocks == 0 {
        return None;
    }
    let opcode = if write { IO_WRITE } else { IO_READ };
    let mut c = with_prps(command(opcode, id, namespace), prp1, prp2);
    c[10] = lba as u32;
    c[11] = (lba >> 32) as u32;
    c[12] = u32::from(blocks - 1);
    Some(c)
}

pub fn flush(id: u16, namespace: u32) -> Command {
    command(IO_FLUSH, id, namespace)
}

/// The data pointers for `bytes` at `data`, a page-aligned device address
/// of a contiguous buffer: PRP1, PRP2 and how many PRP list entries (at
/// `list`) PRP2 points to. List entry `i` is `data + (i + 1) * PAGE`.
pub fn prps(data: u64, list: u64, bytes: u64) -> Option<(u64, u64, u64)> {
    if bytes == 0 || bytes > COMMAND_BYTES || !data.is_multiple_of(PAGE) {
        return None;
    }
    let pages = bytes.div_ceil(PAGE);
    Some(match pages {
        1 => (data, 0, 0),
        2 => (data, data + PAGE, 0),
        _ => (data, list, pages - 1),
    })
}

/// A completion queue entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub result: u32,
    pub sq_head: u16,
    pub sq_id: u16,
    pub id: u16,
    pub phase: bool,
    /// Status code type and status code; 0 = success.
    pub status: u16,
}

pub fn completion(dw: [u32; 4]) -> Completion {
    Completion {
        result: dw[0],
        sq_head: dw[2] as u16,
        sq_id: (dw[2] >> 16) as u16,
        id: dw[3] as u16,
        phase: (dw[3] >> 16) & 1 != 0,
        status: ((dw[3] >> 17) & 0x7ff) as u16,
    }
}

/// The completion queue entry that `dword` reads, once the controller has written it: `None` while
/// the entry still has the phase of the queue's previous lap. The dword with the phase is read
/// first. Read last, it could be new beside older dwords, if the controller writes the entry in
/// between (DOS-223). `dword` must keep its reads in order.
pub fn poll_completion(phase: bool, mut dword: impl FnMut(u64) -> u32) -> Option<Completion> {
    let last = dword(12);
    if completion([0, 0, 0, last]).phase != phase {
        return None;
    }
    Some(completion([dword(0), dword(4), dword(8), last]))
}

/// The controller as Identify Controller describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    pub serial: [u8; 20],
    pub model: [u8; 40],
    /// Maximum data transfer, in bytes; 0 = no limit.
    pub max_transfer: u64,
    /// A volatile write cache is present (Flush is meaningful).
    pub write_cache: bool,
    pub namespaces: u32,
    /// How long a normal shutdown may take: `RTD3E` in whole seconds, at
    /// least 5 s and at most 60 s, as Linux does.
    pub shutdown_timeout_ns: u64,
}

impl Controller {
    pub fn model(&self) -> &str {
        text(&self.model)
    }
    pub fn serial(&self) -> &str {
        text(&self.serial)
    }
}

fn text(bytes: &[u8]) -> &str {
    core::str::from_utf8(bytes)
        .unwrap_or("?")
        .trim_matches(|c: char| c == ' ' || c == '\0')
}

/// ASCII fields: bytes that are not printable ASCII become `?`.
fn ascii<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut out = [b' '; N];
    for (slot, &byte) in out.iter_mut().zip(bytes) {
        *slot = match byte {
            0 => b' ',
            0x20..=0x7e => byte,
            _ => b'?',
        };
    }
    out
}

pub fn parse_controller(data: &[u8; 4096], min_page_shift: u8) -> Controller {
    let mdts = data[77];
    let max_transfer = if mdts == 0 || u32::from(mdts) + u32::from(min_page_shift) >= 64 {
        0
    } else {
        1u64 << (u32::from(mdts) + u32::from(min_page_shift))
    };
    Controller {
        serial: ascii(&data[4..24]),
        model: ascii(&data[24..64]),
        max_transfer,
        write_cache: data[525] & 1 != 0,
        namespaces: u32::from_le_bytes([data[516], data[517], data[518], data[519]]),
        shutdown_timeout_ns: shutdown_timeout_ns(u32::from_le_bytes([
            data[88], data[89], data[90], data[91],
        ])),
    }
}

/// `RTD3E` (microseconds; 0 = not reported) as a shutdown timeout.
pub fn shutdown_timeout_ns(rtd3e_us: u32) -> u64 {
    u64::from(rtd3e_us).div_ceil(1_000_000).clamp(5, 60) * 1_000_000_000
}

/// Namespaces after the first that [`ActiveNamespaces`] keeps by ID; more are only counted.
pub const NAMED_UNUSED: usize = 4;

/// An active namespace ID list: the driver uses the first namespace and names the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveNamespaces {
    pub first: u32,
    /// The IDs after the first, in the list's order; unused slots are 0.
    pub unused: [u32; NAMED_UNUSED],
    /// How many there are after the first.
    pub unused_count: usize,
}

/// The active namespaces of one list page (up to 1024 IDs, ended by a 0), or `None` when there
/// is no usable one.
pub fn active_namespaces(data: &[u8; 4096]) -> Option<ActiveNamespaces> {
    let mut ids = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|id| u32::from_le_bytes(*id))
        .take_while(|&id| id != 0 && id < 0xffff_fff0);
    let mut list = ActiveNamespaces {
        first: ids.next()?,
        unused: [0; NAMED_UNUSED],
        unused_count: 0,
    };
    for id in ids {
        if let Some(slot) = list.unused.get_mut(list.unused_count) {
            *slot = id;
        }
        list.unused_count += 1;
    }
    Some(list)
}

/// A namespace as Identify Namespace describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Namespace {
    pub blocks: u64,
    pub block_size: u64,
}

pub fn parse_namespace(data: &[u8; 4096]) -> Result<Namespace, &'static str> {
    let blocks = u64::from_le_bytes(data[0..8].try_into().unwrap_or([0; 8]));
    if blocks == 0 {
        return Err("namespace has no blocks");
    }
    let flbas = data[26];
    let count = u16::from(data[25]) + 1;
    let format = u16::from(flbas & 0xf) | (u16::from((flbas >> 5) & 0x3) << 4);
    if format >= count || format >= 64 {
        return Err("namespace LBA format out of range");
    }
    let at = 128 + 4 * usize::from(format);
    let lbaf = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    if lbaf & 0xffff != 0 {
        return Err("namespace uses metadata");
    }
    let block_size = match (lbaf >> 16) & 0xff {
        9 => 512,
        12 => 4096,
        _ => return Err("namespace block size is not 512 or 4096 bytes"),
    };
    Ok(Namespace { blocks, block_size })
}

/// `count` sectors from `sector` lie on a disk of `capacity` sectors.
pub fn check_request(capacity: u64, sector: u64, count: u64) -> Result<(), &'static str> {
    match sector.checked_add(count) {
        Some(end) if count > 0 && end <= capacity => Ok(()),
        _ => Err("request beyond disk end"),
    }
}

/// The self-test's write pattern, as in the other block drivers (tests/run.sh
/// checks it on the image file).
pub fn pattern(sector: u64, index: usize) -> u8 {
    (((sector & 0xff) as u8).wrapping_mul(31)) ^ (index as u8) ^ 0x5a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_and_doorbells() {
        // QEMU: MQES 2047, CQR, TO 15, DSTRD 0, CSS NVM, MPSMIN 0.
        let cap = capabilities(0x0f01_07ff, 0x0000_0020);
        assert_eq!(cap.max_entries, 2048);
        assert_eq!(cap.ready_timeout_ns, 7_500_000_000);
        assert!(cap.nvm && cap.min_page_shift == 12 && cap.doorbell_stride == 0);
        assert_eq!(cap.unusable(), None);
        assert_eq!(capabilities(0, 0x20).ready_timeout_ns, 500_000_000);
        assert_eq!(
            capabilities(0x0f01_07ff, 0).unusable(),
            Some("controller has no NVM command set")
        );
        assert!(capabilities(0x0f01_07ff, 0x0001_0020).unusable().is_some());
        assert!(capabilities(0x0f01_0003, 0x20).unusable().is_some());
        // Stride 4 << 8 = 1 KiB: queue 1's CQ doorbell at 0x1c00 still fits.
        assert_eq!(capabilities(0x0f01_07ff, 0x28).unusable(), None);
        assert!(capabilities(0x0f01_07ff, 0x29).unusable().is_some());
        assert_eq!(doorbell(0, 0, false), 0x1000);
        assert_eq!(doorbell(0, 0, true), 0x1004);
        assert_eq!(doorbell(0, 1, false), 0x1008);
        assert_eq!(doorbell(2, 1, true), 0x1000 + 3 * 16);
        assert_eq!(controller_config(), 0x0046_0001);
        assert_eq!(admin_queue_attributes(), 0x0007_0007);
    }

    #[test]
    fn commands() {
        let c = read_write(7, true, 1, 0x1_2345_6789, 16, 0x5000, 0x4000).unwrap();
        assert_eq!(c[0], 0x0007_0001);
        assert_eq!(c[1], 1);
        assert_eq!((c[6], c[7], c[8], c[9]), (0x5000, 0, 0x4000, 0));
        assert_eq!((c[10], c[11], c[12]), (0x2345_6789, 1, 15));
        assert!(read_write(1, false, 1, 0, 0, 0, 0).is_none());
        assert_eq!(read_write(1, false, 1, 0, 1, 0, 0).unwrap()[0], 0x0001_0002);
        let c = identify(3, CNS_CONTROLLER, 0, 0x1_0000_5000);
        assert_eq!((c[0], c[6], c[7], c[10]), (0x0003_0006, 0x5000, 1, 1));
        let c = create_io_cq(4, 1, 0x3000, true);
        assert_eq!((c[0], c[10], c[11]), (0x0004_0005, 0x0007_0001, 3));
        assert_eq!(create_io_cq(4, 1, 0x3000, false)[11], 1);
        let c = create_io_sq(5, 1, 0x2000, 1);
        assert_eq!(
            (c[0], c[10], c[11]),
            (0x0005_0001, 0x0007_0001, 0x0001_0001)
        );
        assert_eq!(set_queue_count(6)[10], 7);
        assert_eq!(flush(9, 1)[0], 0x0009_0000);
    }

    #[test]
    fn data_pointers() {
        let data = 0x10_5000;
        assert_eq!(prps(data, 0x4000, 512), Some((data, 0, 0)));
        assert_eq!(prps(data, 0x4000, PAGE), Some((data, 0, 0)));
        assert_eq!(prps(data, 0x4000, PAGE + 512), Some((data, data + PAGE, 0)));
        assert_eq!(prps(data, 0x4000, 3 * PAGE), Some((data, 0x4000, 2)));
        assert_eq!(prps(data, 0x4000, 64 << 10), Some((data, 0x4000, 15)));
        assert_eq!(prps(data, 0x4000, COMMAND_BYTES), Some((data, 0x4000, 27)));
        assert_eq!(prps(data, 0x4000, COMMAND_BYTES + 512), None);
        assert_eq!(prps(data, 0x4000, 0), None);
        assert_eq!(prps(data + 8, 0x4000, 512), None);
    }

    #[test]
    fn completions() {
        let c = completion([5, 0, 0x0001_0003, 0x0001_0009]);
        assert_eq!(
            (c.result, c.sq_head, c.sq_id, c.id, c.phase, c.status),
            (5, 3, 1, 9, true, 0)
        );
        // Status: SCT 0, SC 0x80 (LBA out of range), DNR set.
        let c = completion([0, 0, 0, (1 << 31) | (0x80 << 17) | 0x0001_0002]);
        assert_eq!((c.phase, c.status), (true, 0x80));
        assert!(!completion([0, 0, 0, 2]).phase);
    }

    /// The controller may write the entry between any two reads of it (DOS-223).
    #[test]
    fn a_completion_is_never_half_read() {
        let old = [0, 0, 0, 0];
        let new = [5, 0, 0x0001_0003, 0x0001_0009];
        for written_after in 0..=4 {
            let mut reads = 0;
            let entry = poll_completion(true, |offset| {
                let entry = if reads < written_after { old } else { new };
                reads += 1;
                entry[offset as usize / 4]
            });
            let expected = (written_after == 0).then(|| completion(new));
            assert_eq!(entry, expected, "written after {written_after} reads");
        }
    }

    fn page() -> Box<[u8; 4096]> {
        Box::new([0u8; 4096])
    }

    #[test]
    fn identify_controller() {
        let mut d = page();
        d[4..12].copy_from_slice(b"TOREN001");
        d[24..34].copy_from_slice(b"QEMU NVMe ");
        d[30] = 0xff;
        d[77] = 5;
        d[516] = 1;
        d[525] = 1;
        let c = parse_controller(&d, 12);
        assert_eq!(c.serial(), "TOREN001");
        assert_eq!(c.model(), "QEMU N?Me");
        assert_eq!(c.max_transfer, 128 * 1024);
        assert!(c.write_cache);
        assert_eq!(c.namespaces, 1);
        assert_eq!(c.shutdown_timeout_ns, 5_000_000_000);
        d[88..92].copy_from_slice(&8_000_000u32.to_le_bytes());
        assert_eq!(parse_controller(&d, 12).shutdown_timeout_ns, 8_000_000_000);
        assert_eq!(shutdown_timeout_ns(8_000_001), 9_000_000_000);
        assert_eq!(shutdown_timeout_ns(u32::MAX), 60_000_000_000);
        d[77] = 0;
        assert_eq!(parse_controller(&d, 12).max_transfer, 0);
        d[77] = 60;
        assert_eq!(parse_controller(&d, 12).max_transfer, 0);
    }

    #[test]
    fn identify_namespace() {
        let mut d = page();
        assert!(parse_namespace(&d).is_err());
        d[0] = 0x00;
        d[1] = 0x08; // 2048 blocks
        d[25] = 1; // two formats
        d[128 + 2] = 9;
        d[132 + 2] = 12;
        assert_eq!(
            parse_namespace(&d),
            Ok(Namespace {
                blocks: 2048,
                block_size: 512
            })
        );
        d[26] = 1;
        assert_eq!(
            parse_namespace(&d),
            Ok(Namespace {
                blocks: 2048,
                block_size: 4096
            })
        );
        d[26] = 2;
        assert!(parse_namespace(&d).is_err());
        d[26] = 0;
        d[128] = 8; // 8 bytes metadata per block
        assert_eq!(parse_namespace(&d), Err("namespace uses metadata"));
        d[128] = 0;
        d[128 + 2] = 10;
        assert!(parse_namespace(&d).is_err());
        let mut list = page();
        assert_eq!(active_namespaces(&list), None);
        list[0] = 3;
        let one = ActiveNamespaces {
            first: 3,
            unused: [0; NAMED_UNUSED],
            unused_count: 0,
        };
        assert_eq!(active_namespaces(&list), Some(one));
        for i in 1..6u8 {
            list[usize::from(i) * 4] = 3 + i;
        }
        let six = ActiveNamespaces {
            first: 3,
            unused: [4, 5, 6, 7],
            unused_count: 5,
        };
        assert_eq!(active_namespaces(&list), Some(six));
        let full = [1u8; 4096];
        assert_eq!(active_namespaces(&full).unwrap().unused_count, 1023);
        assert!(check_request(8, 7, 1).is_ok() && check_request(8, 7, 2).is_err());
        assert!(check_request(8, 0, 0).is_err() && check_request(8, u64::MAX, 2).is_err());
    }
}

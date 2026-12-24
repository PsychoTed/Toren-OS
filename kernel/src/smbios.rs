//! SMBIOS (DMTF DSP0134): the machine's maker, model and firmware, for the
//! hardware test (`test=hwtest`, docs/HWTEST.md). Read-only. The serial
//! numbers and the UUID are never shown or kept: only a short BLAKE2s hash of
//! them goes into the machine name, so a log can be shared publicly and still
//! tell two machines of the same model apart.

use alloc::string::String;
use blake2::{Blake2s256, Digest};

use crate::mm::{self, MapFlags};

/// What the hardware test prints about the machine.
#[cfg_attr(not(feature = "selftest"), allow(dead_code))] // the rest is for the hardware test
pub struct Identity {
    /// (major, minor) SMBIOS version.
    pub version: (u8, u8),
    pub vendor: String,
    pub product: String,
    pub product_version: String,
    pub board: String,
    pub bios: String,
    /// `<vendor>-<product>-<8 hex digits>`, file-name safe.
    pub machine_id: String,
    /// Whether a serial number or UUID went into the hash (false: two
    /// machines of one model get the same name).
    pub unique: bool,
}

/// The longest structure table read (SMBIOS 3 gives only a maximum size).
const MAX_TABLE: usize = 64 * 1024;

/// Read the SMBIOS tables. None without an entry point Limine reported, or
/// when the entry point or table cannot be mapped or fails its checks.
pub fn read() -> Option<Identity> {
    let entries = crate::limine::smbios()?;
    let identity = read_table(entries);
    crate::skipped::note("SMBIOS", 1, u64::from(identity.is_some()), "entry point or table not usable");
    identity
}

fn read_table((entry_32, entry_64): (u64, u64)) -> Option<Identity> {
    let (version, table, all) = entry_point_64(entry_64).or_else(|| entry_point_32(entry_32))?;
    let len = all.min(MAX_TABLE);
    if len < 4 {
        return None;
    }
    let bytes = mapped(table, len)?;
    if all > len && !ends(bytes) {
        crate::skipped::note("SMBIOS table bytes", all as u64, len as u64, "limit 64 KiB");
    }
    Some(parse(version, bytes))
}

fn mapped(phys: u64, len: usize) -> Option<&'static [u8]> {
    if phys == 0 {
        return None;
    }
    let p = mm::map_phys(phys, len as u64, MapFlags::READ).ok()?;
    // SAFETY: `map_phys` mapped `len` bytes read-only; firmware tables are
    // never freed or written while the kernel runs.
    Some(unsafe { core::slice::from_raw_parts(p as *const u8, len) })
}

fn checksum_ok(b: &[u8]) -> bool {
    b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) == 0
}

fn u16_at(b: &[u8], off: usize) -> u64 {
    u16::from_le_bytes([b[off], b[off + 1]]) as u64
}

fn u32_at(b: &[u8], off: usize) -> u64 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]) as u64
}

/// "_SM3_": (version, table address, maximum table size).
fn entry_point_64(phys: u64) -> Option<((u8, u8), u64, usize)> {
    let head = mapped(phys, 24)?;
    let len = head[6] as usize;
    if &head[..5] != b"_SM3_" || !(24..=32).contains(&len) || !checksum_ok(&mapped(phys, len)?[..len]) {
        return None;
    }
    let table = u32_at(head, 0x10) | (u32_at(head, 0x14) << 32);
    Some(((head[7], head[8]), table, u32_at(head, 0x0c) as usize))
}

/// "_SM_" with its "_DMI_" part: (version, table address, table length).
fn entry_point_32(phys: u64) -> Option<((u8, u8), u64, usize)> {
    let head = mapped(phys, 31)?;
    let len = head[5] as usize;
    if &head[..4] != b"_SM_" || !(31..=32).contains(&len) || &head[0x10..0x15] != b"_DMI_" {
        return None;
    }
    if !checksum_ok(&mapped(phys, len)?[..len]) || !checksum_ok(&head[0x10..0x1f]) {
        return None;
    }
    Some(((head[6], head[7]), u32_at(head, 0x18), u16_at(head, 0x16) as usize))
}

/// One structure: its formatted part and its string set.
struct Structure<'a> {
    kind: u8,
    formatted: &'a [u8],
    strings: &'a [u8],
}

impl Structure<'_> {
    /// String number `self.formatted[off]` (1-based; 0 = none), printable
    /// ASCII only, trimmed, at most 48 characters.
    fn string(&self, off: usize) -> String {
        let Some(&n) = self.formatted.get(off) else { return String::new() };
        if n == 0 {
            return String::new();
        }
        let raw = self.strings.split(|&b| b == 0).nth(n as usize - 1).unwrap_or(&[]);
        let text: String = raw.iter().filter(|b| (0x20..0x7f).contains(*b)).map(|&b| b as char).take(48).collect();
        String::from(text.trim())
    }

    fn bytes(&self, off: usize, len: usize) -> Option<&[u8]> {
        self.formatted.get(off..off + len)
    }
}

/// The structure after all others.
const END: u8 = 127;

/// Does the table end within these bytes? SMBIOS 3 gives only the most that it can be.
fn ends(b: &[u8]) -> bool {
    let used: usize = structures(b).map(|s| s.formatted.len() + s.strings.len() + 1).sum();
    b.get(used) == Some(&END)
}

/// Walk the structures, stopping at [`END`], a malformed header or the
/// end of the bytes.
fn structures(mut b: &[u8]) -> impl Iterator<Item = Structure<'_>> {
    core::iter::from_fn(move || {
        if b.len() < 4 {
            return None;
        }
        let (kind, hlen) = (b[0], b[1] as usize);
        if hlen < 4 || hlen > b.len() || kind == END {
            return None;
        }
        // The string set ends with two NUL bytes (just two when empty).
        let rest = &b[hlen..];
        let end = rest.windows(2).position(|w| w == [0, 0])?;
        let s = Structure { kind, formatted: &b[..hlen], strings: &rest[..end + 1] };
        b = &rest[end + 2..];
        Some(s)
    })
}

/// Text firmware vendors leave in fields they did not fill in.
fn placeholder(s: &str) -> bool {
    const FILLERS: &[&str] = &[
        "to be filled by o.e.m.", "default string", "system serial number", "not specified", "none",
        "not applicable", "invalid", "o.e.m.", "oem", "system product name", "system manufacturer",
        "system version", "chassis serial number", "base board serial number", "0", "00000000",
        "123456789", "0123456789", "serial", "unknown",
    ];
    let t = s.trim();
    t.is_empty() || FILLERS.iter().any(|f| t.eq_ignore_ascii_case(f))
}

fn useful(s: String) -> Option<String> {
    (!placeholder(&s)).then_some(s)
}

/// Lowercase letters and digits, other runs as one '-', at most 24.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            if out.len() >= 24 {
                break;
            }
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    // Firmware often repeats the model ("Strix GL504GV_GL504GV"): keep a part once.
    let mut parts: alloc::vec::Vec<&str> = alloc::vec::Vec::new();
    for part in out.split('-') {
        if parts.last() != Some(&part) {
            parts.push(part);
        }
    }
    let out = parts.join("-");
    if out.is_empty() { String::from("unknown") } else { out }
}

fn parse(version: (u8, u8), table: &[u8]) -> Identity {
    let (mut vendor, mut product, mut product_version) = (None, None, None);
    let (mut board_vendor, mut board_product) = (None, None);
    let mut bios = String::new();
    let mut hash = Blake2s256::new();
    hash.update(b"toren-hwtest-v1\0");
    let mut unique = false;
    for s in structures(table) {
        match s.kind {
            0 => {
                let parts = [s.string(4), s.string(5), s.string(8)];
                bios = parts.iter().filter(|p| !placeholder(p)).map(String::as_str).collect::<alloc::vec::Vec<_>>().join(" ");
            }
            1 if vendor.is_none() => {
                vendor = useful(s.string(4));
                product = useful(s.string(5));
                product_version = useful(s.string(6));
                if let Some(serial) = useful(s.string(7)) {
                    hash.update(b"serial\0");
                    hash.update(serial.as_bytes());
                    unique = true;
                }
                // UUID: all 0x00 or all 0xFF means "not set".
                if let Some(uuid) = s.bytes(8, 16).filter(|u| !u.iter().all(|&b| b == 0) && !u.iter().all(|&b| b == 0xff)) {
                    hash.update(b"\0uuid\0");
                    hash.update(uuid);
                    unique = true;
                }
            }
            2 if board_vendor.is_none() => {
                board_vendor = useful(s.string(4));
                board_product = useful(s.string(5));
                if let Some(serial) = useful(s.string(7)) {
                    hash.update(b"\0board\0");
                    hash.update(serial.as_bytes());
                    unique = true;
                }
            }
            _ => {}
        }
    }
    let digest = hash.finalize();
    let name_vendor = vendor.as_deref().or(board_vendor.as_deref()).unwrap_or("unknown");
    let name_product = product.as_deref().or(board_product.as_deref()).unwrap_or("unknown");
    let mut machine_id = alloc::format!("{}-{}-", slug(name_vendor), slug(name_product));
    for b in &digest[..4] {
        machine_id.push_str(&alloc::format!("{b:02x}"));
    }
    let board = match (board_vendor, board_product) {
        (Some(v), Some(p)) => alloc::format!("{v} {p}"),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => String::new(),
    };
    Identity {
        version,
        vendor: vendor.unwrap_or_default(),
        product: product.unwrap_or_default(),
        product_version: product_version.unwrap_or_default(),
        board,
        bios,
        machine_id,
        unique,
    }
}

/// Self-test: a hand-made table with filler text and a real serial gives
/// the expected name; the same model without the serial a different one.
#[cfg(feature = "selftest")]
pub fn test_parse() -> bool {
    let table: &[u8] = &[
        // Type 0: vendor 1, version 2, date 3.
        0, 0x18, 0, 0, 1, 2, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        b'A', b'c', b'm', b'e', 0, b'1', b'.', b'0', 0, b'0', b'1', b'/', b'0', b'2', 0, 0,
        // Type 1: maker 1, product 2, version 3 (filler), serial 4, UUID all FF.
        1, 0x1b, 1, 0, 1, 2, 3, 4, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 6, 0, 0,
        b'L', b'E', b'N', b'O', b'V', b'O', 0, b'T', b'h', b'i', b'n', b'k', b'P', b'a', b'd', b' ', b'X', b'2',
        b'3', b'0', 0, b'N', b'o', b'n', b'e', 0, b'S', b'N', b'4', b'2', 0, 0,
        // End.
        127, 4, 0, 0, 0, 0,
    ];
    let id = parse((3, 4), table);
    let mut no_serial = alloc::vec::Vec::from(table);
    // Serial string number 4 -> 0 (offset of type 1's byte 7).
    no_serial[40 + 7] = 0;
    let other = parse((3, 4), &no_serial);
    ends(table)
        && !ends(&table[..80])
        && slug("Strix GL504GV_GL504GV") == "strix-gl504gv"
        && id.vendor == "LENOVO"
        && id.product == "ThinkPad X230"
        && id.product_version.is_empty()
        && id.bios == "Acme 1.0 01/02"
        && id.unique
        && id.machine_id.starts_with("lenovo-thinkpad-x230-")
        && id.machine_id.len() == "lenovo-thinkpad-x230-".len() + 8
        && !other.unique
        && other.machine_id != id.machine_id
}

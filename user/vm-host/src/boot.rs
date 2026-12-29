// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts Linux in the guest's memory the way its 64-bit boot protocol wants it
//! (docs.kernel.org/arch/x86/boot.html), with an MP table that names the CPU and the I/O APIC.

use super::ioapic;
use super::memory::Memory;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NotLinux,
    /// The kernel cannot start in 64-bit mode at the address used here.
    Unsupported,
    CommandLineTooLong,
    TooLarge,
}

/// Where the guest's CPU starts, in 64-bit mode.
#[derive(Debug, PartialEq, Eq)]
pub struct Start {
    pub entry: u64,
    /// CR3: the first 4 GiB, mapped to themselves.
    pub page_tables: u64,
    /// RSI.
    pub parameters: u64,
}

/// Where the guest has its memory: the first MiB, and from `high` to `end`. Linux keeps its devices out of the first MiB,
/// so a card only ever hears addresses of the high part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub high: u64,
    pub end: u64,
}

impl Layout {
    /// `size` in all, as far down as it can be. The high part begins with a page of 2 MiB, so that the kernel can use such
    /// pages for it.
    pub const fn low(size: u64) -> Self {
        Self {
            high: TWO_MIB,
            end: TWO_MIB - HIGH_MEMORY + size,
        }
    }

    /// Where in the memory, with its two parts behind each other, `length` bytes at `address` are. `None` unless one part
    /// has them all.
    pub fn offset(&self, address: u64, length: u64) -> Option<u64> {
        let end = address.checked_add(length)?;
        if end <= HIGH_MEMORY {
            Some(address)
        } else {
            (address >= self.high && end <= self.end).then(|| address - self.high + HIGH_MEMORY)
        }
    }

    /// The first address in the high part where Linux can work, and never below where it prefers to be.
    fn kernel(&self) -> u64 {
        if self.high <= KERNEL {
            KERNEL
        } else {
            self.high
        }
    }

    /// The same for every kernel that [`load`] accepts.
    pub fn start(&self) -> Start {
        Start {
            entry: self.kernel() + 0x200,
            page_tables: PAGE_TABLES,
            parameters: PARAMETERS,
        }
    }
}

const PAGE_TABLES: u64 = 0x9000;
const PARAMETERS: u64 = 0x1_0000;
const COMMAND_LINE: u64 = 0x2_0000;
const COMMAND_LINE_MAX: usize = 2048;
/// The last KiB below 640 KiB, one of the places where Linux looks for it.
const MP_TABLE: u64 = 0x9_fc00;
pub const HIGH_MEMORY: u64 = 0x10_0000;
const KERNEL: u64 = 0x100_0000;
const TWO_MIB: u64 = 0x20_0000;
const GIB: u64 = 1 << 30;

pub fn load(
    memory: &mut impl Memory,
    layout: Layout,
    kernel: &[u8],
    ramdisk: &[u8],
    command_line: &[u8],
) -> Result<(), Error> {
    let byte = |at: usize| kernel.get(at).copied().ok_or(Error::NotLinux);
    let word = |at: usize| -> Result<u32, Error> {
        let bytes = kernel.get(at..at + 4).ok_or(Error::NotLinux)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    if kernel.get(0x202..0x206) != Some(b"HdrS") {
        // The signature is at 0x202 and the version follows it.
        return Err(Error::NotLinux);
    }
    let version = word(0x206)? & 0xffff;
    let alignment = u64::from(word(0x230)?);
    // Loaded high, relocatable, and with an entry for 64-bit mode.
    if version < 0x20c || byte(0x211)? & 1 == 0 || byte(0x234)? == 0 || byte(0x236)? & 1 == 0 {
        return Err(Error::Unsupported);
    }
    if alignment == 0 || !layout.kernel().is_multiple_of(alignment) {
        return Err(Error::Unsupported);
    }
    if command_line.len() >= COMMAND_LINE_MAX.min(word(0x238)? as usize) {
        return Err(Error::CommandLineTooLong);
    }
    if layout.high < HIGH_MEMORY || layout.end > 4 * GIB || layout.end < layout.high {
        return Err(Error::Unsupported);
    }
    let setup_sectors = match byte(0x1f1)? {
        0 => 4,
        sectors => usize::from(sectors),
    };
    let image = kernel
        .get((setup_sectors + 1) * 512..)
        .ok_or(Error::NotLinux)?;
    // Room for the unpacked kernel, which works in place.
    let kernel_end = layout.kernel() + u64::from(word(0x260)?).max(image.len() as u64);
    let ramdisk_at = layout
        .end
        .checked_sub(ramdisk.len() as u64)
        .ok_or(Error::TooLarge)?
        & !0xfff;
    if ramdisk_at < kernel_end {
        return Err(Error::TooLarge);
    }

    let mut parameters = [0u8; 4096];
    let header_end = 0x202 + usize::from(byte(0x201)?);
    let header = kernel.get(0x1f1..header_end).ok_or(Error::NotLinux)?;
    parameters[0x1f1..header_end].copy_from_slice(header);
    let mut put = |at: usize, data: &[u8]| parameters[at..at + data.len()].copy_from_slice(data);
    // A boot loader without a number of its own.
    put(0x210, &[0xff]);
    put(0x218, &(ramdisk_at as u32).to_le_bytes());
    put(0x21c, &(ramdisk.len() as u32).to_le_bytes());
    put(0x228, &(COMMAND_LINE as u32).to_le_bytes());
    let ranges = [(0, MP_TABLE), (layout.high, layout.end - layout.high)];
    put(0x1e8, &[ranges.len() as u8]);
    for (i, (start, length)) in ranges.into_iter().enumerate() {
        let at = 0x2d0 + 20 * i;
        put(at, &start.to_le_bytes());
        put(at + 8, &length.to_le_bytes());
        put(at + 16, &1u32.to_le_bytes());
    }

    let mut ok = memory.write(PARAMETERS, &parameters);
    ok &= memory.write(COMMAND_LINE, command_line);
    ok &= memory.write(COMMAND_LINE + command_line.len() as u64, &[0]);
    ok &= memory.write(layout.kernel(), image) && memory.write(ramdisk_at, ramdisk);
    ok &= memory.write(PAGE_TABLES, &((PAGE_TABLES + 0x1000) | 3).to_le_bytes());
    ok &= memory.write(
        PAGE_TABLES + 0x1000,
        &((PAGE_TABLES + 0x2000) | 3).to_le_bytes(),
    );
    for gib in 1..4 {
        ok &= memory.write(
            PAGE_TABLES + 0x1000 + 8 * gib,
            &((PAGE_TABLES + 0x2000 + 0x1000 * gib) | 3).to_le_bytes(),
        );
    }
    for i in 0..4 * 512 {
        // Present, writable, a 2 MiB page.
        ok &= memory.write(
            PAGE_TABLES + 0x2000 + 8 * i,
            &((i * TWO_MIB) | 0x83).to_le_bytes(),
        );
    }
    let (table, length) = mp_table();
    ok &= memory.write(MP_TABLE, &table[..length]);
    if !ok {
        return Err(Error::TooLarge);
    }
    Ok(())
}

/// Intel's MultiProcessor Specification 1.4: the pointer, then one CPU, one ISA bus and one I/O APIC, whose
/// inputs are ISA interrupts (edge triggered).
fn mp_table() -> ([u8; 512], usize) {
    const TABLE: usize = 16;
    const ISA_LINES: u8 = 16;
    let mut out = [0u8; 512];
    let mut at = TABLE + 44;
    let mut entry = |data: &[u8]| {
        out[at..at + data.len()].copy_from_slice(data);
        at += data.len();
    };
    // Enabled boot CPU, local APIC version 0x14.
    entry(&[
        0, 0, 0x14, 3, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    entry(b"\x01\x00ISA   ");
    entry(&[2, 1, 0x11, 1]);
    entry(&(ioapic::ADDRESS as u32).to_le_bytes());
    for line in 0..ISA_LINES {
        entry(&[3, 0, 0, 0, 0, line, 1, line]);
    }
    let length = (at - TABLE) as u16;
    out[TABLE..TABLE + 4].copy_from_slice(b"PCMP");
    out[TABLE + 4..TABLE + 6].copy_from_slice(&length.to_le_bytes());
    out[TABLE + 6] = 4;
    out[TABLE + 8..TABLE + 28].copy_from_slice(b"TOREN   DRIVER VM   ");
    out[TABLE + 34..TABLE + 36].copy_from_slice(&(3 + u16::from(ISA_LINES)).to_le_bytes());
    out[TABLE + 36..TABLE + 40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
    out[TABLE + 7] = checksum(&out[TABLE..at]);
    out[..4].copy_from_slice(b"_MP_");
    out[4..8].copy_from_slice(&(MP_TABLE as u32 + TABLE as u32).to_le_bytes());
    out[8] = 1;
    out[9] = 4;
    out[10] = checksum(&out[..TABLE]);
    (out, at)
}

/// The byte that makes the sum zero.
fn checksum(data: &[u8]) -> u8 {
    data.iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte))
        .wrapping_neg()
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::memory::tests::Ram;

    const LOW: Layout = Layout::low(64 << 20);

    fn linux() -> Vec<u8> {
        let mut kernel = vec![0u8; 0x1000];
        kernel[0x1f1] = 1;
        kernel[0x201] = 0x6a;
        kernel[0x202..0x206].copy_from_slice(b"HdrS");
        kernel[0x206..0x208].copy_from_slice(&[0x0f, 2]);
        kernel[0x211] = 1;
        kernel[0x230..0x234].copy_from_slice(&0x20_0000u32.to_le_bytes());
        kernel[0x234] = 1;
        kernel[0x236] = 1;
        kernel[0x238..0x23c].copy_from_slice(&2047u32.to_le_bytes());
        kernel[0x260..0x264].copy_from_slice(&0x100_0000u32.to_le_bytes());
        kernel[0x400] = 0xaa;
        kernel
    }

    #[test]
    fn everything_is_where_linux_looks() {
        let mut ram = Ram(vec![0; 65 << 20]);
        load(&mut ram, LOW, &linux(), b"disk", b"quiet").unwrap();
        assert_eq!(LOW.start().entry, 0x100_0200);
        assert_eq!(ram.0[0x100_0000], 0xaa);
        assert_eq!(&ram.0[0x2_0000..0x2_0006], b"quiet\0");
        assert_eq!(&ram.0[0x40f_f000..0x40f_f004], b"disk");
        assert_eq!(&ram.0[0x1_0218..0x1_0220], &[0, 0xf0, 0x0f, 4, 4, 0, 0, 0]);
        assert_eq!(ram.0[0x1_01e8], 2);
        // Both sums of the MP table are zero.
        assert_eq!(&ram.0[0x9_fc00..0x9_fc04], b"_MP_");
        assert_eq!(checksum(&ram.0[0x9_fc00..0x9_fc10]), 0);
        let length = usize::from(ram.0[0x9_fc14]) + usize::from(ram.0[0x9_fc15]) * 256;
        assert_eq!(length, 44 + 20 + 8 * 18);
        assert_eq!(checksum(&ram.0[0x9_fc10..0x9_fc10 + length]), 0);
    }

    /// The first MiB is at 0, the rest far away.
    struct Split(Vec<u8>, Vec<u8>, u64);

    impl Memory for Split {
        fn read(&self, _: u64, _: &mut [u8]) -> bool {
            false
        }
        fn write(&mut self, address: u64, data: &[u8]) -> bool {
            let (part, at) = match address.checked_sub(self.2) {
                Some(at) => (&mut self.1, at as usize),
                None => (&mut self.0, address as usize),
            };
            part.get_mut(at..at + data.len())
                .map(|part| part.copy_from_slice(data))
                .is_some()
        }
    }

    #[test]
    fn linux_can_be_far_up() {
        let high = 0x7400_0000;
        let layout = Layout {
            high,
            end: high + (64 << 20),
        };
        let mut ram = Split(vec![0; 1 << 20], vec![0; 64 << 20], high);
        load(&mut ram, layout, &linux(), b"disk", b"quiet").unwrap();
        assert_eq!(layout.start().entry, high + 0x200);
        assert_eq!(ram.1[0], 0xaa);
        assert_eq!(&ram.1[0x3ff_f000..0x3ff_f004], b"disk");
        // The map says where the memory is.
        assert_eq!(ram.0[0x1_02d0 + 20..0x1_02d0 + 28], high.to_le_bytes());
        // The page tables lead to the kernel: the second GiB, and its 2 MiB page.
        assert_eq!(ram.0[0xa008..0xa010], 0xc003u64.to_le_bytes());
        let page = 0xc000 + 8 * ((high as usize >> 21) & 511);
        assert_eq!(ram.0[page..page + 8], (high | 0x83).to_le_bytes());
        // The devices find the same bytes, and nothing between or outside the two parts.
        assert_eq!(layout.offset(0xf_ffff, 1), Some(0xf_ffff));
        assert_eq!(layout.offset(high, 1), Some(0x10_0000));
        assert_eq!(layout.offset(layout.end - 1, 1), Some((65 << 20) - 1));
        for (address, length) in [
            (0xf_ffff, 2),
            (0x10_0000, 1),
            (high - 1, 2),
            (layout.end, 1),
            (u64::MAX, 2),
        ] {
            assert_eq!(layout.offset(address, length), None);
        }
        assert_eq!(LOW.offset(0xf_ffff, 2), None);
        assert_eq!(LOW.offset(0x20_0000, 1), Some(0x10_0000));
        assert_eq!(LOW.offset((65 << 20) - 1, 1), Some((64 << 20) - 1));
        assert_eq!(LOW.offset((65 << 20) - 1, 2), None);
        // Not where Linux cannot be.
        let odd = Layout {
            high: high + 4096,
            ..layout
        };
        assert_eq!(
            load(&mut ram, odd, &linux(), b"", b""),
            Err(Error::Unsupported)
        );
    }

    #[test]
    fn refuses_what_it_cannot_start() {
        let mut ram = Ram(vec![0; 65 << 20]);
        let mut old = linux();
        old[0x236] = 0;
        assert_eq!(load(&mut ram, LOW, &old, b"", b""), Err(Error::Unsupported));
        assert_eq!(load(&mut ram, LOW, b"MZ", b"", b""), Err(Error::NotLinux));
        assert_eq!(
            load(&mut ram, LOW, &linux(), b"", &[b'a'; 2047]),
            Err(Error::CommandLineTooLong)
        );
        assert_eq!(
            load(&mut ram, LOW, &linux(), &vec![0; 48 << 20], b""),
            Err(Error::TooLarge)
        );
        assert_eq!(
            load(
                &mut Ram(vec![0; 1 << 20]),
                Layout::low(1 << 20),
                &linux(),
                b"",
                b""
            ),
            Err(Error::TooLarge)
        );
    }

    #[test]
    fn a_cut_or_damaged_kernel_cannot_panic() {
        let kernel = linux();
        let mut ram = Ram(vec![0; 41 << 20]);
        for length in (0..0x420).chain([0x1000]) {
            let _ = load(
                &mut ram,
                Layout::low(40 << 20),
                &kernel[..length],
                b"disk",
                b"quiet",
            );
        }
        for at in 0x1f1..0x280 {
            for value in [0, 1, 0x7f, 0xff] {
                let mut damaged = kernel.clone();
                damaged[at] = value;
                let _ = load(&mut ram, Layout::low(40 << 20), &damaged, b"disk", b"quiet");
            }
        }
    }
}

// SPDX-License-Identifier: MIT OR Apache-2.0
//! Simulerade enheter för tester: strömavbrott och felinjektion.
//!
//! - [`CrashDevice`] har en skrivcache som en verklig disk. Strömmen kan klippas efter ett valt
//!   antal operationer, och [`CrashDevice::crash_image`] ger sedan ett av de tillstånd som en disk
//!   *får* lämna efter sig enligt kontraktet i [`super`]: allt som flushats finns kvar, och varje
//!   block som skrivits sedan dess har vilken som helst av sina versioner (eller en blandning
//!   sektor för sektor om rivna skrivningar är påslagna). Samma idé som CrashMonkey och
//!   dm-log-writes på Linux (TESTING.md).
//! - [`FaultDevice`] lägger läsfel, skrivfel och tyst korruption (bitflippar vid läsning) runt en
//!   annan enhet.
//!
//! Slumpen kommer från [`SimRng`], som är deterministisk så att varje fel går att återskapa från
//! ett frö. Den är **inte** kryptografisk och får bara användas i tester.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;

use super::{BlockDevice, IoError, MemDevice, check_blocks, check_range};
use crate::format::BLOCK_SIZE;

/// Sektorstorlek för rivna skrivningar. En disk garanterar i bästa fall att en sektor skrivs
/// helt eller inte alls, inte ett helt block.
pub const SECTOR_SIZE: usize = 512;

/// Deterministisk slumpgenerator för tester (SplitMix64). Inte kryptografisk.
#[derive(Debug, Clone)]
pub struct SimRng(u64);

impl SimRng {
    /// Ny generator från ett frö.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Nästa 64-bitarsvärde.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Ett värde i `[0, n)`. `n` måste vara större än 0. (Liten skevhet spelar ingen roll i tester.)
    pub fn below(&mut self, n: u64) -> u64 {
        assert!(n > 0, "SimRng::below(0)");
        self.next_u64() % n
    }
}

/// En version av ett block som skrivits sedan senaste flush.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Version {
    Data(Vec<u8>),
    /// Kastat (TRIM). Blir nollor om det når disken.
    Discarded,
}

/// Enhet med skrivcache och simulerat strömavbrott. Se modulens dokumentation.
#[derive(Debug, Clone)]
pub struct CrashDevice {
    /// Det som garanterat överlever ett avbrott.
    durable: Vec<u8>,
    /// Det läsningar ser.
    current: Vec<u8>,
    /// Versioner per block sedan senaste lyckade flush, i skrivordning.
    pending: BTreeMap<u64, Vec<Version>>,
    /// Antal skriv-, flush- och discard-anrop hittills.
    ops: u64,
    /// Strömmen går när `ops` når det här värdet.
    cut_at: Option<u64>,
    powered: bool,
}

impl CrashDevice {
    /// Ny nollställd enhet med `blocks` block.
    pub fn new(blocks: u64) -> Self {
        Self::from_image(MemDevice::new(blocks))
    }

    /// Enhet vars beständiga innehåll är `image` (t.ex. avbilden efter ett tidigare avbrott, för
    /// att testa avbrott under återhämtning).
    pub fn from_image(image: MemDevice) -> Self {
        let data = image.into_image();
        Self {
            current: data.clone(),
            durable: data,
            pending: BTreeMap::new(),
            ops: 0,
            cut_at: None,
            powered: true,
        }
    }

    /// Klipper strömmen när `n` skriv-, flush- eller discard-anrop har gjorts (räknat från
    /// enhetens början). Anrop nummer `n` och alla senare returnerar [`IoError::PowerLost`].
    /// Det anropet kan ändå ha nått disken (data hamnar i cachen men räknas inte som flushat).
    pub fn cut_power_after(&mut self, n: u64) {
        self.cut_at = Some(n);
    }

    /// Klipper strömmen nu.
    pub fn cut_power(&mut self) {
        self.powered = false;
    }

    /// Om strömmen är på.
    pub fn is_powered(&self) -> bool {
        self.powered
    }

    /// Antal skriv-, flush- och discard-anrop hittills (även misslyckade).
    pub fn ops(&self) -> u64 {
        self.ops
    }

    /// Antal block med oflushade ändringar.
    pub fn pending_blocks(&self) -> usize {
        self.pending.len()
    }

    /// Det som garanterat finns kvar efter ett avbrott.
    pub fn durable_image(&self) -> MemDevice {
        MemDevice::from_image(self.durable.clone()).expect("blockmultipel")
    }

    /// Ett tillstånd som disken får lämna efter ett avbrott just nu. Utan rivna skrivningar har
    /// varje oflushat block exakt en av sina versioner (det beständiga innehållet eller någon
    /// skrivning sedan dess). Med `torn` blandas dessutom ungefär vart fjärde sådant block sektor
    /// för sektor.
    pub fn crash_image(&self, rng: &mut SimRng, torn: bool) -> MemDevice {
        let mut img = self.durable.clone();
        for (&block, versions) in &self.pending {
            let off = block as usize * BLOCK_SIZE;
            let old = self.durable[off..off + BLOCK_SIZE].to_vec();
            let choices: Vec<&[u8]> = core::iter::once(old.as_slice())
                .chain(versions.iter().map(|v| match v {
                    Version::Data(d) => d.as_slice(),
                    Version::Discarded => &ZERO_BLOCK[..],
                }))
                .collect();
            let n = choices.len() as u64;
            let dst = &mut img[off..off + BLOCK_SIZE];
            if torn && rng.below(4) == 0 {
                for (s, chunk) in dst.chunks_mut(SECTOR_SIZE).enumerate() {
                    let src = choices[rng.below(n) as usize];
                    chunk.copy_from_slice(&src[s * SECTOR_SIZE..(s + 1) * SECTOR_SIZE]);
                }
            } else {
                dst.copy_from_slice(choices[rng.below(n) as usize]);
            }
        }
        MemDevice::from_image(img).expect("blockmultipel")
    }

    /// Alla versioner ett block kan ha efter ett avbrott just nu (beständigt innehåll först).
    /// För tester som kontrollerar `crash_image`.
    pub fn possible_versions(&self, block: u64) -> Vec<Vec<u8>> {
        let off = block as usize * BLOCK_SIZE;
        let mut out = vec![self.durable[off..off + BLOCK_SIZE].to_vec()];
        for v in self.pending.get(&block).into_iter().flatten() {
            out.push(match v {
                Version::Data(d) => d.clone(),
                Version::Discarded => ZERO_BLOCK.to_vec(),
            });
        }
        out
    }

    /// Räknar ett anrop och avgör om strömmen går. `Ok(true)` = anropet är det som klipper.
    fn begin_op(&mut self) -> Result<bool, IoError> {
        if !self.powered {
            return Err(IoError::PowerLost);
        }
        self.ops += 1;
        if self.cut_at.is_some_and(|n| self.ops >= n) {
            self.powered = false;
            return Ok(true);
        }
        Ok(false)
    }
}

const ZERO_BLOCK: [u8; BLOCK_SIZE] = [0; BLOCK_SIZE];

impl BlockDevice for CrashDevice {
    fn block_count(&self) -> u64 {
        (self.durable.len() / BLOCK_SIZE) as u64
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        if !self.powered {
            return Err(IoError::PowerLost);
        }
        check_range(self.block_count(), block, buf.len())?;
        let off = block as usize * BLOCK_SIZE;
        buf.copy_from_slice(&self.current[off..off + buf.len()]);
        Ok(())
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        check_range(self.block_count(), block, buf.len())?;
        let cut = self.begin_op()?;
        for (i, data) in buf.chunks(BLOCK_SIZE).enumerate() {
            let b = block + i as u64;
            let off = b as usize * BLOCK_SIZE;
            self.current[off..off + BLOCK_SIZE].copy_from_slice(data);
            self.pending
                .entry(b)
                .or_default()
                .push(Version::Data(data.to_vec()));
        }
        if cut { Err(IoError::PowerLost) } else { Ok(()) }
    }

    fn flush(&mut self) -> Result<(), IoError> {
        if self.begin_op()? {
            // Avbrott under flush: inget är garanterat, allt i cachen förblir obestämt.
            return Err(IoError::PowerLost);
        }
        self.durable.copy_from_slice(&self.current);
        self.pending.clear();
        Ok(())
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        check_blocks(self.block_count(), block, count)?;
        let cut = self.begin_op()?;
        for b in block..block + count {
            let off = b as usize * BLOCK_SIZE;
            self.current[off..off + BLOCK_SIZE].fill(0);
            self.pending.entry(b).or_default().push(Version::Discarded);
        }
        if cut { Err(IoError::PowerLost) } else { Ok(()) }
    }
}

/// Felinjektion runt en annan enhet.
#[derive(Debug)]
pub struct FaultDevice<D> {
    inner: D,
    read_errors: BTreeSet<u64>,
    write_errors: BTreeSet<u64>,
    /// Bitflippar som läggs på vid läsning: block → (byte i blocket, mask).
    flips: BTreeMap<u64, Vec<(usize, u8)>>,
}

impl<D: BlockDevice> FaultDevice<D> {
    /// Inga fel förrän de läggs till.
    pub fn new(inner: D) -> Self {
        Self {
            inner,
            read_errors: BTreeSet::new(),
            write_errors: BTreeSet::new(),
            flips: BTreeMap::new(),
        }
    }

    /// Läsning av `block` ger [`IoError::Medium`] (trasig sektor som disken själv upptäcker).
    pub fn fail_reads(&mut self, block: u64) {
        self.read_errors.insert(block);
    }

    /// Skrivning till `block` ger [`IoError::Medium`], och inget i anropet skrivs.
    pub fn fail_writes(&mut self, block: u64) {
        self.write_errors.insert(block);
    }

    /// Tyst korruption: läsning av `block` lyckas men byte `byte` XOR:as med `mask`.
    /// Panik om `byte` ligger utanför blocket eller `mask` är 0 (ett testfel).
    pub fn flip_on_read(&mut self, block: u64, byte: usize, mask: u8) {
        assert!(byte < BLOCK_SIZE && mask != 0, "ogiltig bitflipp");
        self.flips.entry(block).or_default().push((byte, mask));
    }

    /// Tar bort alla injicerade fel.
    pub fn clear(&mut self) {
        self.read_errors.clear();
        self.write_errors.clear();
        self.flips.clear();
    }

    /// Den inre enheten.
    pub fn inner(&self) -> &D {
        &self.inner
    }

    /// Den inre enheten, för att ändra den direkt.
    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.inner
    }

    /// Tar tillbaka den inre enheten.
    pub fn into_inner(self) -> D {
        self.inner
    }
}

impl<D: BlockDevice> BlockDevice for FaultDevice<D> {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let count = check_range(self.block_count(), block, buf.len())?;
        if let Some(&b) = self.read_errors.range(block..block + count).next() {
            return Err(IoError::Medium { block: b });
        }
        self.inner.read(block, buf)?;
        for (&b, flips) in self.flips.range(block..block + count) {
            let base = (b - block) as usize * BLOCK_SIZE;
            for &(byte, mask) in flips {
                buf[base + byte] ^= mask;
            }
        }
        Ok(())
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        let count = check_range(self.block_count(), block, buf.len())?;
        if let Some(&b) = self.write_errors.range(block..block + count).next() {
            return Err(IoError::Medium { block: b });
        }
        self.inner.write(block, buf)
    }

    fn flush(&mut self) -> Result<(), IoError> {
        self.inner.flush()
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.inner.discard(block, count)
    }
}

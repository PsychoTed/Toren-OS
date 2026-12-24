//! Minnespooler: fysiskt minne beskrivet med egenskaper i stället för typ
//! ("RAM", "VRAM"). Samma idé som Vulkans memory heaps/types, se
//! ARCHITECTURE.md 2.2. Program och drivrutiner kommer att fråga efter
//! egenskaper ("CPU-synligt, GPU-läsbart"), inte efter hårdvara, så att samma
//! kod fungerar på Pi 5 (delat minne), bärbara (integrerad grafik) och
//! stationära med grafikkort (separat VRAM).
//!
//! v0.2: poolerna beskrivs och visas (`pools`), men bara systempoolen har en
//! allokator (`frame`). VRAM-pooler läggs till av grafikdrivrutiner senare.

use crate::limine;
use crate::sync::Mutex;

pub const CPU_VISIBLE: u32 = 1 << 0;
pub const DEVICE_LOCAL: u32 = 1 << 1;
pub const CONTIGUOUS: u32 = 1 << 2;
pub const COHERENT: u32 = 1 << 3;
pub const CACHEABLE: u32 = 1 << 4;
pub const WRITE_COMBINING: u32 = 1 << 5;

#[derive(Clone, Copy)]
pub enum PoolKind {
    System,
    Framebuffer,
}

#[derive(Clone, Copy)]
pub struct Pool {
    pub kind: PoolKind,
    pub base: u64,
    pub size: u64,
    pub flags: u32,
}

const MAX_POOLS: usize = 8;

pub static POOLS: Mutex<([Option<Pool>; MAX_POOLS], usize)> = Mutex::new(([None; MAX_POOLS], 0));

/// False if there is no room.
fn add(p: Pool) -> bool {
    let mut g = POOLS.lock();
    let n = g.1;
    if n < MAX_POOLS {
        g.0[n] = Some(p);
        g.1 += 1;
    }
    n < MAX_POOLS
}

pub fn init() {
    let (total, _) = super::frame::stats();
    let (mut seen, mut used) = (1, 0);
    used += u64::from(add(Pool { kind: PoolKind::System, base: 0, size: total * super::PAGE_SIZE, flags: CPU_VISIBLE | COHERENT | CACHEABLE }));
    if let Some(map) = limine::MEMMAP.response() {
        for e in map.entries().filter(|e| e.kind == limine::MEMMAP_FRAMEBUFFER) {
            seen += 1;
            used += u64::from(add(Pool { kind: PoolKind::Framebuffer, base: e.base, size: e.length, flags: CPU_VISIBLE | DEVICE_LOCAL | CONTIGUOUS | WRITE_COMBINING }));
        }
    }
    crate::skipped::note("memory pools", seen, used, "limit 8");
}

pub fn list() -> ([Option<Pool>; MAX_POOLS], usize) {
    *POOLS.lock()
}

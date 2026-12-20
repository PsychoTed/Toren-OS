// SPDX-License-Identifier: MIT OR Apache-2.0
#![forbid(unsafe_code)]
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Ready,
    Running,
    Clear,
    Hit,
}
#[derive(Clone, Copy, Default)]
pub struct Cell {
    pub charge: bool,
    pub marked: bool,
    pub open: bool,
    pub count: u8,
}
pub const MODES: [(usize, usize, usize); 3] = [(9, 9, 10), (16, 16, 40), (30, 16, 99)];
// The backend owns heap initialization. Construct the initial board inline.
pub struct Cells([Cell; 480], usize);
impl core::ops::Deref for Cells {
    type Target = [Cell];
    fn deref(&self) -> &[Cell] {
        &self.0[..self.1]
    }
}
impl core::ops::DerefMut for Cells {
    fn deref_mut(&mut self) -> &mut [Cell] {
        &mut self.0[..self.1]
    }
}
pub struct Field {
    pub width: usize,
    pub height: usize,
    pub charges: usize,
    pub cells: Cells,
    pub phase: Phase,
    seed: u64,
    remaining: usize,
}
impl Field {
    pub fn new(mode: usize, seed: u64) -> Self {
        let (width, height, charges) = MODES[mode];
        Self {
            width,
            height,
            charges,
            seed,
            remaining: width * height - charges,
            cells: Cells([Cell::default(); 480], width * height),
            phase: Phase::Ready,
        }
    }
    fn neighbors(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let w = self.width;
        let x = i % w;
        let y = i / w;
        (y.saturating_sub(1)..=(y + 1).min(self.height - 1))
            .flat_map(move |r| (x.saturating_sub(1)..=(x + 1).min(w - 1)).map(move |c| r * w + c))
            .filter(move |&j| j != i)
    }
    fn place(&mut self, first: usize) {
        // Partial shuffle excluding the probe and its ring, for a clear landing.
        let mut pool: Vec<_> = (0..self.cells.len())
            .filter(|&i| i != first && !self.neighbors(first).any(|j| j == i))
            .collect();
        for _ in 0..self.charges {
            self.seed = self
                .seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let i = pool.swap_remove((self.seed >> 32) as usize % pool.len());
            self.cells[i].charge = true;
            for j in self.neighbors(i) {
                self.cells[j].count += 1;
            }
        }
        self.phase = Phase::Running;
    }
    pub fn play(&mut self, i: usize, mark: bool) {
        if matches!(self.phase, Phase::Clear | Phase::Hit) || self.cells[i].open {
            return;
        }
        if mark {
            self.cells[i].marked ^= true;
            return;
        }
        if self.cells[i].marked {
            return;
        }
        if self.phase == Phase::Ready {
            self.place(i)
        }
        if self.cells[i].charge {
            self.phase = Phase::Hit;
            self.cells[i].open = true;
            return;
        }
        let mut queue = vec![i];
        while let Some(j) = queue.pop() {
            let c = &mut self.cells[j];
            if c.marked || c.open {
                continue;
            }
            c.open = true;
            self.remaining -= 1;
            if c.count == 0 {
                queue.extend(self.neighbors(j))
            }
        }
        if self.remaining == 0 {
            self.phase = Phase::Clear
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_and_exact() {
        for mode in 0..3 {
            for seed in 0..32 {
                let mut b = Field::new(mode, seed);
                let i = seed as usize * 17 % b.cells.len();
                b.play(i, false);
                assert!(b.cells[i].open && !b.cells[i].charge);
                assert_eq!(b.cells.iter().filter(|c| c.charge).count(), b.charges);
                for (j, c) in b.cells.iter().enumerate() {
                    assert_eq!(
                        c.count as usize,
                        b.neighbors(j).filter(|&k| b.cells[k].charge).count()
                    )
                }
            }
        }
    }
    #[test]
    fn flood_respects_marks() {
        let mut b = Field::new(0, 7);
        b.play(1, true);
        b.play(1, false);
        assert_eq!(b.phase, Phase::Ready);
        b.play(0, false);
        assert!(!b.cells[1].open);
        assert!(b.cells[9].open && b.cells[10].open);
        for (i, c) in b.cells.iter().enumerate() {
            if c.open && c.count == 0 {
                assert!(b.neighbors(i).all(|j| b.cells[j].open || b.cells[j].marked))
            }
        }
    }
    #[test]
    fn clear_and_hit_lock_board() {
        for lose in [true, false] {
            let mut b = Field::new(1, 1);
            b.play(0, false);
            for i in 0..b.cells.len() {
                if b.cells[i].charge == lose {
                    b.play(i, false)
                }
            }
            assert_eq!(b.phase, if lose { Phase::Hit } else { Phase::Clear });
            let i = b.cells.iter().position(|c| !c.open).unwrap();
            b.play(i, true);
            assert!(!b.cells[i].marked);
        }
    }
}

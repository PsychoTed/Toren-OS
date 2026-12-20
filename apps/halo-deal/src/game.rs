//! Piles 0..7 are columns, 7 is stock, 8 waste, 9..13 suit homes.
use alloc::{collections::VecDeque, vec::Vec};
const UNDO_LIMIT: usize = 1000;
pub const STOCK: usize = 7;
pub const WASTE: usize = 8;
pub const HOME: usize = 9;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card(pub u8);
impl Card {
    pub fn suit(self) -> usize {
        self.0 as usize / 13
    }
    pub fn rank(self) -> u8 {
        self.0 % 13 + 1
    }
    fn fits(self, on: Card) -> bool {
        self.rank() + 1 == on.rank() && self.suit() % 2 != on.suit() % 2
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Board {
    pub piles: [Vec<Card>; 13],
    pub hidden: [usize; 7],
}
pub struct Game {
    pub board: Board,
    pub seed: u64,
    pub draw: usize,
    pub history: VecDeque<Board>,
    pub moves: i64,
}
impl Game {
    pub fn new(seed: u64, draw: usize) -> Self {
        let mut b = Board::default();
        let mut deck: Vec<_> = (0..52).map(Card).collect();
        let mut x = seed;
        for i in (1..52).rev() {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            deck.swap(i, (x >> 32) as usize % (i + 1));
        }
        for i in 0..7 {
            b.hidden[i] = i;
            b.piles[i] = deck.split_off(deck.len() - i - 1);
        }
        b.piles[STOCK] = deck;
        Self {
            seed,
            draw,
            board: b,
            history: VecDeque::new(),
            moves: 0,
        }
    }
    fn record(&mut self, count: bool) {
        if self.history.len() == UNDO_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(self.board.clone());
        if count {
            self.moves = self.moves.saturating_add(1);
        }
    }
    pub fn undo(&mut self) {
        if let Some(b) = self.history.pop_back() {
            self.board = b
        }
    }
    pub fn deal(&mut self) -> bool {
        let b = &mut self.board;
        if b.piles[STOCK].is_empty() && b.piles[WASTE].is_empty() {
            return false;
        }
        let drawing = !b.piles[STOCK].is_empty();
        self.record(drawing);
        let b = &mut self.board;
        if b.piles[STOCK].is_empty() {
            b.piles.swap(STOCK, WASTE);
            b.piles[STOCK].reverse();
        } else {
            for _ in 0..self.draw {
                if let Some(c) = b.piles[STOCK].pop() {
                    b.piles[WASTE].push(c)
                }
            }
        }
        true
    }
    pub fn pick(&self, p: usize, i: usize) -> bool {
        let b = &self.board;
        i < b.piles[p].len()
            && (if p < 7 {
                i >= b.hidden[p]
            } else {
                p != STOCK && i + 1 == b.piles[p].len()
            })
    }
    pub fn play(&mut self, p: usize, i: usize, q: usize) -> bool {
        if p == q || !self.pick(p, i) {
            return false;
        }
        let b = &mut self.board;
        let c = b.piles[p][i];
        let dest = &b.piles[q];
        let ok = if q < 7 {
            dest.last().map_or(c.rank() == 13, |&top| c.fits(top))
        } else {
            q == HOME + c.suit() && i + 1 == b.piles[p].len() && c.rank() as usize == dest.len() + 1
        };
        if !ok {
            return false;
        }
        self.record(true);
        let b = &mut self.board;
        let run = b.piles[p].split_off(i);
        b.piles[q].extend(run);
        if p < 7 && b.hidden[p] > 0 && b.hidden[p] == i {
            b.hidden[p] -= 1
        }
        true
    }
    pub fn send(&mut self, p: usize, i: usize) -> bool {
        self.board.piles[p]
            .get(i)
            .copied()
            .is_some_and(|c| self.play(p, i, HOME + c.suit()))
    }
    pub fn step(&mut self) -> bool {
        (0..7)
            .chain([WASTE])
            .any(|p| self.send(p, self.board.piles[p].len().saturating_sub(1)))
    }
    pub fn won(&self) -> bool {
        self.board.piles[HOME..].iter().all(|v| v.len() == 13)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legal_and_illegal() {
        let mut g = Game::new(20, 1);
        let start = g.board.clone();
        assert!(!g.play(5, 4, 6));
        assert!(!g.play(5, 5, STOCK));
        assert!(!g.play(STOCK, 23, 1));
        assert!(g.play(5, 5, 6));
        assert_eq!(g.board.hidden[5], 4);
        assert!(!g.play(6, 7, 5));
        g.undo();
        assert_eq!(g.board, start);
    }
    #[test]
    fn bounded_undo_keeps_recent_states_and_counts_only_draws_and_plays() {
        let mut g = Game::new(20, 1);
        for _ in 0..25 {
            assert!(g.deal());
        }
        let boundary = g.board.clone();
        for _ in 0..UNDO_LIMIT {
            assert!(g.deal());
        }
        assert_eq!(g.history.len(), UNDO_LIMIT);
        assert_eq!(g.moves, 984);
        for _ in 0..=UNDO_LIMIT {
            g.undo();
        }
        assert_eq!(g.board, boundary);
        assert_eq!(g.moves, 984);
        assert!(g.play(5, 5, 6));
        g.undo();
        assert_eq!(g.moves, 985);
    }
    #[test]
    fn recycle_and_rewind() {
        for d in [1, 3] {
            let mut g = Game::new(1, d);
            let start = g.board.clone();
            for i in 1..=24 / d {
                assert!(g.deal());
                assert_eq!(g.board.piles[WASTE].len(), i * d)
            }
            assert!(g.deal());
            assert_eq!(g.board, start);
            g.undo();
            assert!(g.board.piles[STOCK].is_empty());
            while !g.history.is_empty() {
                g.undo()
            }
            assert_eq!(g.board, start)
        }
    }
    #[test]
    fn solution() {
        let mut g = Game::new(20, 1);
        assert!(!g.won());
        for (p, i, q) in [
            (5, 5, 6),
            (0, 0, 5),
            (8, 4, 6),
            (4, 4, 6),
            (5, 4, 4),
            (5, 3, 1),
            (6, 6, 1),
            (6, 4, 3),
            (8, 5, 0),
            (1, 0, 0),
            (8, 6, 1),
            (8, 7, 0),
            (8, 8, 6),
            (8, 8, 2),
            (3, 3, 2),
            (8, 9, 1),
            (2, 1, 1),
            (2, 0, 0),
            (8, 8, 0),
            (8, 7, 2),
            (8, 7, 1),
            (8, 6, 1),
            (4, 3, 1),
            (8, 5, 6),
            (3, 2, 6),
            (8, 6, 6),
            (8, 6, 4),
            (8, 7, 4),
            (6, 2, 4),
            (5, 2, 6),
            (6, 0, 1),
            (4, 2, 6),
            (4, 1, 2),
            (3, 1, 4),
            (5, 1, 2),
            (8, 5, 2),
            (8, 3, 2),
        ] {
            while g.step() {}
            while !g.play(p, i, q) {
                assert!(!g.board.piles[STOCK].is_empty());
                g.deal();
                while g.step() {}
            }
        }
        while g.step() {}
        assert!(g.won());
        g.undo();
        assert!(!g.won());
        assert!(g.step());
        assert!(g.won())
    }
}

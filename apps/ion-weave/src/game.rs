#![forbid(unsafe_code)]
use alloc::vec::Vec;

const LEVELS: [&str; 5] = [
    include_str!("../levels/1.txt"),
    include_str!("../levels/2.txt"),
    include_str!("../levels/3.txt"),
    include_str!("../levels/4.txt"),
    include_str!("../levels/5.txt"),
];
pub const W: f32 = 480.;
pub const H: f32 = 440.;
pub const BAR: f32 = 405.;
pub const R: f32 = 6.;
pub const STEP: f32 = 1. / 120.;
pub const STEEL: u8 = 3;
pub fn cell(i: usize) -> (f32, f32) {
    (10. + 58. * (i % 8) as f32, 72. + 25. * (i / 8) as f32)
}
fn parse(grid: &str) -> Vec<u8> {
    grid.lines()
        .flat_map(|line| {
            assert_eq!(line.len(), 8);
            line.bytes().map(|b| match b {
                b'.' => 0,
                b'1' => 1,
                b'2' => 2,
                b'#' => STEEL,
                _ => panic!("invalid grid"),
            })
        })
        .collect()
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Ready,
    Flight,
    Lost,
    Won,
}

pub struct Game {
    pub x: f32,
    pub y: f32,
    vx: f32,
    vy: f32,
    pub bar: f32,
    pub cells: Vec<u8>,
    pub lives: u8,
    pub score: u32,
    pub level: usize,
    pub phase: Phase,
    pub paused: bool,
    pub slow: bool,
    pub span: f32,
    pub drag: f32,
    rng: u32,
}
impl Game {
    pub fn new(seed: u32) -> Self {
        Self {
            x: W / 2.,
            y: BAR - R,
            vx: 120.,
            vy: -260.,
            bar: W / 2.,
            cells: parse(LEVELS[0]),
            lives: 3,
            score: 0,
            level: 0,
            phase: Phase::Ready,
            paused: false,
            slow: false,
            span: 0.,
            drag: 0.,
            rng: seed,
        }
    }
    pub fn half(&self) -> f32 {
        if self.span > 0. { 66. } else { 42. }
    }
    pub fn steer(&mut self, x: f32) {
        self.bar = x.clamp(self.half(), W - self.half());
        if self.phase == Phase::Ready {
            self.x = self.bar;
        }
    }
    pub fn launch(&mut self) {
        if !self.paused && self.phase == Phase::Ready {
            self.phase = Phase::Flight;
        }
    }
    fn reset(&mut self) {
        self.phase = Phase::Ready;
        self.y = BAR - R;
        self.vx = 120.;
        self.vy = -260. - self.level as f32 * 25.;
        self.span = 0.;
        self.drag = 0.;
        self.steer(W / 2.);
    }
    fn strike(&mut self, i: usize) {
        if self.cells[i] == STEEL {
            return;
        }
        self.cells[i] -= 1;
        self.score += 50;
        if self.cells[i] != 0 {
            return;
        }
        self.rng = self.rng.wrapping_mul(1664525).wrapping_add(1013904223);
        match self.rng >> 29 {
            0 => self.span = 8.,
            1 => self.drag = 6.,
            _ => {}
        }
        if self.cells.iter().all(|&b| b == 0 || b == STEEL) {
            if self.level + 1 == LEVELS.len() {
                self.phase = Phase::Won;
            } else {
                self.level += 1;
                self.cells = parse(LEVELS[self.level]);
                self.reset();
            }
        }
    }
    pub fn step(&mut self, input: f32, dt: f32) {
        if self.paused || matches!(self.phase, Phase::Lost | Phase::Won) {
            return;
        }
        self.span = (self.span - dt).max(0.);
        self.drag = (self.drag - dt).max(0.);
        self.steer(self.bar + input * 390. * dt);
        if self.phase != Phase::Flight {
            return;
        }
        let mut left =
            dt * if self.slow { 0.5 } else { 1. } * if self.drag > 0. { 0.65 } else { 1. };
        // Consume the remainder after each impact. Bound pathological corner contacts.
        for _ in 0..12 {
            let mut time = left;
            let mut hit = None;
            let mut consider = |t: f32, h: Hit| {
                if t >= 0. && t <= time {
                    time = t;
                    hit = Some(h)
                }
            };
            if self.vx != 0. {
                consider(
                    (if self.vx > 0. { W - R } else { R } - self.x) / self.vx,
                    Hit::Wall(true),
                );
            }
            if self.vy < 0. {
                consider((R - self.y) / self.vy, Hit::Wall(false));
            } else if self.vy > 0. {
                let t = (BAR - R - self.y) / self.vy;
                if (self.x + self.vx * t - self.bar).abs() <= self.half() + R {
                    consider(t, Hit::Shield);
                }
            }
            for (i, &b) in self.cells.iter().enumerate() {
                if b == 0 {
                    continue;
                }
                let (x, y) = cell(i);
                let (a, b) = slab(self.x, self.vx, x - R, x + 54. + R);
                let (c, d) = slab(self.y, self.vy, y - R, y + 21. + R);
                if a.max(c) <= b.min(d) {
                    consider(a.max(c), Hit::Cell(i, a > c));
                }
            }
            self.x += time * self.vx;
            self.y += time * self.vy;
            left -= time;
            match hit {
                None => break,
                Some(Hit::Shield) => {
                    let offset = ((self.x - self.bar) / self.half()).clamp(-1., 1.);
                    let speed = 290. + self.level as f32 * 25.;
                    self.vx = speed * 0.8 * offset;
                    self.vy = -libm::sqrtf(speed * speed - self.vx * self.vx);
                }
                Some(Hit::Wall(side) | Hit::Cell(_, side)) => {
                    if side {
                        self.vx = -self.vx;
                    } else {
                        self.vy = -self.vy;
                    }
                    if let Some(Hit::Cell(i, _)) = hit {
                        self.strike(i);
                        if self.phase != Phase::Flight {
                            return;
                        }
                    }
                }
            }
            if left <= 0. {
                break;
            }
        }
        if self.y > H + R {
            self.lives -= 1;
            self.reset();
            if self.lives == 0 {
                self.phase = Phase::Lost;
            }
        }
    }
}
#[derive(Clone, Copy)]
enum Hit {
    Wall(bool),
    Cell(usize, bool),
    Shield,
}
// Entry and exit times for a ray against one expanded box axis.
fn slab(p: f32, v: f32, lo: f32, hi: f32) -> (f32, f32) {
    if v == 0. {
        return if (lo..=hi).contains(&p) {
            (f32::NEG_INFINITY, f32::INFINITY)
        } else {
            (f32::INFINITY, f32::NEG_INFINITY)
        };
    }
    let a = (lo - p) / v;
    let b = (hi - p) / v;
    (a.min(b), a.max(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flight() -> Game {
        let mut g = Game::new(73);
        g.launch();
        g
    }
    #[test]
    fn grids() {
        for level in LEVELS {
            let cells = parse(level);
            assert!(cells.iter().any(|&v| v == 1 || v == 2));
            assert!(cells.len() <= 64);
        }
    }
    #[test]
    fn walls() {
        let mut g = flight();
        g.x = W - R - 0.1;
        g.y = R + 0.1;
        g.step(0., STEP);
        assert!(g.vx < 0. && g.vy > 0.);
    }
    #[test]
    fn shield_angle_and_sweep() {
        for offset in [-42., 0., 42.] {
            let mut g = flight();
            g.x += offset;
            g.y = 370.;
            g.vy = 9000.;
            g.vx = 0.;
            g.step(0., STEP);
            assert!(g.vy < -160.);
            assert_eq!(g.vx, offset / 42. * 232.);
        }
    }
    #[test]
    fn fast_ray_hits_nearest_cell() {
        for hp in [1, 2, STEEL] {
            let mut g = flight();
            g.cells.fill(0);
            g.cells[0] = 1;
            g.cells[8] = hp;
            g.x = 30.;
            g.y = 145.;
            g.vy = -9000.;
            g.vx = 0.;
            g.step(0., STEP);
            assert!(g.vy > 0.);
            assert_eq!(g.cells[0], 1);
            assert_eq!(g.cells[8], if hp == STEEL { hp } else { hp - 1 });
            if hp == 2 {
                g.strike(8);
                assert_eq!(g.cells[8], 0);
            }
        }
    }
    #[test]
    fn loss_and_end() {
        let mut g = flight();
        for lives in (0..3).rev() {
            g.launch();
            g.y = H + R;
            g.vy = 300.;
            g.step(0., STEP);
            assert_eq!(g.lives, lives);
        }
        assert_eq!(g.phase, Phase::Lost);
    }
    #[test]
    fn advance_and_win() {
        let mut g = flight();
        for level in 0..5 {
            assert_eq!(g.level, level);
            g.launch();
            g.cells = alloc::vec![1, STEEL];
            g.strike(0);
        }
        assert_eq!(g.phase, Phase::Won);
    }
    #[test]
    fn paused_time_and_expiry() {
        let mut g = flight();
        g.drag = STEP;
        g.span = STEP;
        g.paused = true;
        let y = g.y;
        g.step(1., STEP);
        assert_eq!((g.span, g.drag, g.y, g.bar), (STEP, STEP, y, W / 2.));
        g.paused = false;
        g.step(1., STEP);
        assert_eq!((g.span, g.drag), (0., 0.));
    }
}

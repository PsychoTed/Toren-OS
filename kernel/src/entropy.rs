// SPDX-License-Identifier: MIT OR Apache-2.0
//! The kernel's random number source (TFS-026, issue #284).
//!
//! Seeding: the CPU's seed source (RDSEED on x86-64, RDRAND if there is no RDSEED) and timing
//! jitter from the cycle counter are hashed together with BLAKE2s-256 (RFC 7693). Output: a
//! fast-key-erasure ChaCha20 generator (RFC 8439 block function): each request first replaces the
//! key with the first 32 bytes of the keystream, so a later memory disclosure cannot reveal earlier
//! output. Before each request the key is reseeded with a fresh hardware value and the cycle
//! counter. This is the shape of Linux's generator since 5.18 (BLAKE2s pool, ChaCha20 output).
//!
//! Quality: with a working hardware source the output is as strong as that source. On a CPU
//! without one (some old CPUs, aarch64 for now) only jitter seeds it, which is not a credible
//! source for keys; callers that make keys must check [`Quality`] (the syscall returns it).

use crate::sync::Mutex;

/// How the generator was seeded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    /// Only cycle-counter jitter: fine for hash salts and layout randomisation, not for keys.
    JitterOnly = 0,
    /// A hardware seed source (RDSEED/RDRAND) plus jitter.
    Hardware = 1,
}

struct State {
    key: [u8; 32],
    quality: Quality,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Jitter samples hashed at seeding. Each is one timed pass over a small table whose path
/// depends on the previous timing; no entropy is credited to them.
const JITTER_SAMPLES: usize = 1024;
/// Hardware words hashed at seeding (256 bits from RDSEED; 512 when RDRAND stands in).
const SEED_WORDS: usize = 8;

/// Seeds the generator if it is not seeded yet. Called once at boot after the timer is set up;
/// [`fill`] also seeds on first use.
pub fn init() -> Quality {
    let mut state = STATE.lock();
    seeded(&mut state).quality
}

fn seeded(state: &mut Option<State>) -> &mut State {
    state.get_or_insert_with(|| {
        let mut h = Blake2s::new();
        h.update(b"toren-os entropy seed v1");
        let mut words = [0u64; SEED_WORDS];
        let hw = crate::arch::hw_seed(&mut words);
        for w in &words[..hw] {
            h.update(&w.to_le_bytes());
        }
        wipe(&mut words);
        jitter(&mut h);
        h.update(&crate::arch::monotonic_ns().to_le_bytes());
        let key = h.finalize();
        let quality = if hw > 0 { Quality::Hardware } else { Quality::JitterOnly };
        State { key, quality }
    })
}

/// Times `JITTER_SAMPLES` short memory walks. The walk's indices depend on the previous delta, so
/// the work itself varies with cache and pipeline state.
fn jitter(h: &mut Blake2s) {
    let mut table = [0u8; 4096];
    let mut idx = 0usize;
    let mut prev = crate::arch::cycle_counter();
    let mut block = [0u8; 64];
    for i in 0..JITTER_SAMPLES {
        for _ in 0..16 {
            idx = (idx.wrapping_mul(31) ^ usize::from(table[idx])).wrapping_add(i) & (table.len() - 1);
            table[idx] = table[idx].wrapping_add(prev as u8);
        }
        let now = crate::arch::cycle_counter();
        let delta = now.wrapping_sub(prev);
        prev = now;
        idx ^= delta as usize & (table.len() - 1);
        let at = (i % 8) * 8;
        block[at..at + 8].copy_from_slice(&delta.to_le_bytes());
        if at == 56 {
            h.update(&block);
        }
    }
    // Keep the walk from being optimised away.
    h.update(&[table[idx]]);
}

/// Fills `out` with random bytes. Reseeds from the hardware source and the cycle counter first.
pub fn fill(out: &mut [u8]) -> Quality {
    let mut guard = STATE.lock();
    let state = seeded(&mut guard);
    let mut h = Blake2s::new();
    h.update(&state.key);
    let mut word = [0u64; 1];
    if crate::arch::hw_seed(&mut word) > 0 {
        h.update(&word[0].to_le_bytes());
    }
    h.update(&crate::arch::cycle_counter().to_le_bytes());
    state.key = h.finalize();
    wipe(&mut word);

    let key = words_le(&state.key);
    let mut block = chacha20_block(&key, [0, 0, 0, 0]);
    // Fast key erasure: the first half of block 0 becomes the next key and is never output.
    state.key.copy_from_slice(&block[..32]);
    let mut done = 0;
    let first = out.len().min(32);
    out[..first].copy_from_slice(&block[32..32 + first]);
    done += first;
    let mut counter = 1u32;
    while done < out.len() {
        block = chacha20_block(&key, [counter, 0, 0, 0]);
        let n = (out.len() - done).min(64);
        out[done..done + n].copy_from_slice(&block[..n]);
        done += n;
        counter += 1;
    }
    wipe(&mut block);
    let mut key = key;
    wipe(&mut key);
    state.quality
}

/// Overwrites `v` with zeros in a way the compiler keeps.
fn wipe<T: Copy + Default>(v: &mut [T]) {
    for x in v.iter_mut() {
        // SAFETY: `x` is a valid, aligned, exclusive reference.
        unsafe { core::ptr::write_volatile(x, T::default()) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

fn words_le(bytes: &[u8; 32]) -> [u32; 8] {
    core::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
}

// ---------------------------------------------------------------- ChaCha20 (RFC 8439 2.3)

fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// One ChaCha20 block. `tail` is state words 12-15: the block counter and the nonce (RFC 8439
/// layout: counter, then a 96-bit nonce).
fn chacha20_block(key: &[u32; 8], tail: [u32; 4]) -> [u8; 64] {
    let mut init = [0u32; 16];
    init[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    init[4..12].copy_from_slice(key);
    init[12..].copy_from_slice(&tail);
    let mut s = init;
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&s[i].wrapping_add(init[i]).to_le_bytes());
    }
    wipe(&mut s);
    wipe(&mut init);
    out
}

// ---------------------------------------------------------------- BLAKE2s-256 (RFC 7693)

const IV: [u32; 8] = [
    0x6A09_E667, 0xBB67_AE85, 0x3C6E_F372, 0xA54F_F53A, 0x510E_527F, 0x9B05_688C, 0x1F83_D9AB, 0x5BE0_CD19,
];

const SIGMA: [[u8; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// Unkeyed BLAKE2s with a 32-byte digest.
struct Blake2s {
    h: [u32; 8],
    t: u64,
    buf: [u8; 64],
    len: usize,
}

impl Blake2s {
    fn new() -> Self {
        let mut h = IV;
        h[0] ^= 0x0101_0000 ^ 32; // depth 1, fanout 1, no key, 32-byte digest
        Self { h, t: 0, buf: [0; 64], len: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            // The last block is compressed only in `finalize` (it carries the final flag).
            if self.len == 64 {
                self.t += 64;
                let buf = self.buf;
                self.compress(&buf, false);
                self.len = 0;
            }
            let n = (64 - self.len).min(data.len());
            self.buf[self.len..self.len + n].copy_from_slice(&data[..n]);
            self.len += n;
            data = &data[n..];
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        self.t += self.len as u64;
        self.buf[self.len..].fill(0);
        let buf = self.buf;
        self.compress(&buf, true);
        let mut out = [0u8; 32];
        for (i, w) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        wipe(&mut self.h);
        wipe(&mut self.buf);
        out
    }

    fn compress(&mut self, block: &[u8; 64], last: bool) {
        let m: [u32; 16] = core::array::from_fn(|i| u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap()));
        let mut v = [0u32; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= self.t as u32;
        v[13] ^= (self.t >> 32) as u32;
        if last {
            v[14] = !v[14];
        }
        for s in &SIGMA {
            let mut g = |a: usize, b: usize, c: usize, d: usize, x: u32, y: u32| {
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
                v[d] = (v[d] ^ v[a]).rotate_right(16);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(12);
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
                v[d] = (v[d] ^ v[a]).rotate_right(8);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(7);
            };
            let m = |i: usize| m[usize::from(s[i])];
            g(0, 4, 8, 12, m(0), m(1));
            g(1, 5, 9, 13, m(2), m(3));
            g(2, 6, 10, 14, m(4), m(5));
            g(3, 7, 11, 15, m(6), m(7));
            g(0, 5, 10, 15, m(8), m(9));
            g(1, 6, 11, 12, m(10), m(11));
            g(2, 7, 8, 13, m(12), m(13));
            g(3, 4, 9, 14, m(14), m(15));
        }
        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }
        wipe(&mut v);
    }
}

#[cfg(feature = "selftest")]
/// Self-test: the RFC test vectors for both primitives, and that two requests differ.
pub fn test_entropy() -> bool {
    // RFC 7693 Appendix B: BLAKE2s-256("abc").
    let mut h = Blake2s::new();
    h.update(b"abc");
    let abc = h.finalize();
    let blake_ok = abc[..8] == [0x50, 0x8C, 0x5E, 0x8C, 0x32, 0x7C, 0x14, 0xE2]
        && abc[24..] == [0x4D, 0x99, 0x9B, 0x4C, 0x86, 0x67, 0x59, 0x82];
    // Multi-block input across the 64-byte boundary: BLAKE2s-256 of 0..=199.
    let mut h = Blake2s::new();
    let data: [u8; 200] = core::array::from_fn(|i| i as u8);
    h.update(&data[..64]);
    h.update(&data[64..]);
    let long = h.finalize();
    let long_ok = long[..8] == BLAKE2S_0_199[..];
    // RFC 8439 2.3.2: key 00..1f, counter 1, nonce 00:00:00:09:00:00:00:4a:00:00:00:00.
    let key: [u32; 8] = core::array::from_fn(|i| u32::from_le_bytes([4 * i as u8, 4 * i as u8 + 1, 4 * i as u8 + 2, 4 * i as u8 + 3]));
    let block = chacha20_block(&key, [1, 0x0900_0000, 0x4a00_0000, 0]);
    let chacha_ok = block[..8] == [0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15]
        && block[56..] == [0xcb, 0xd0, 0x83, 0xe8, 0xa2, 0x50, 0x3c, 0x4e];
    let (mut a, mut b) = ([0u8; 100], [0u8; 100]);
    fill(&mut a);
    fill(&mut b);
    let differ = a != b && a.iter().any(|&x| x != 0);
    if !(blake_ok && long_ok && chacha_ok && differ) {
        crate::test::line(format_args!("entropy blake2s={blake_ok} multi={long_ok} chacha20={chacha_ok} differ={differ}"));
    }
    blake_ok && long_ok && chacha_ok && differ
}

#[cfg(feature = "selftest")]
/// The first 8 bytes of BLAKE2s-256 over the bytes 0, 1, ..., 199 (Python `hashlib.blake2s`).
const BLAKE2S_0_199: [u8; 8] = [0x6d, 0x24, 0x4e, 0x1a, 0x06, 0xce, 0x4e, 0xf5];

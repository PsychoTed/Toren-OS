// SPDX-License-Identifier: MIT OR Apache-2.0
//! The kernel's random number source (TFS-026, issue #284).
//!
//! Seeding: the CPU's seed source (RDSEED on x86-64, RDRAND if there is no RDSEED) and timing
//! jitter from the cycle counter are hashed together with BLAKE2s-256 (RFC 7693, RustCrypto
//! `blake2`). Output: a fast-key-erasure ChaCha20 generator (RFC 8439, RustCrypto `chacha20`):
//! each request first replaces the key with the first 32 bytes of the keystream, so a later memory
//! disclosure cannot reveal earlier output. Before each request the key is reseeded with a fresh hardware value and the cycle
//! counter. This is the shape of Linux's generator since 5.18 (BLAKE2s pool, ChaCha20 output).
//!
//! Quality: with a working hardware source the output is as strong as that source. On a CPU
//! without one (some old CPUs, aarch64 for now) only jitter seeds it, which is not a credible
//! source for keys; callers that make keys must check [`Quality`] (the syscall returns it).

use crate::sync::Mutex;
use blake2::{Blake2s256, Digest};
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};

// chacha20 picks AVX2/SSE2/NEON at run time unless built with its software backend, and the
// kernel saves no SIMD registers (kernel/.cargo/config.toml sets the flag).
#[cfg(not(chacha20_backend = "soft"))]
compile_error!("build the kernel with --cfg chacha20_backend=\"soft\" (kernel/.cargo/config.toml)");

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
    state.get_or_insert_with(first_state)
}

/// Not inlined: `jitter` has a 4 KiB table on the stack, which must not be in the frame of every [`fill`].
#[cold]
#[inline(never)]
fn first_state() -> State {
    let mut h = Blake2s256::new();
    h.update(b"toren-os entropy seed v1");
    let mut words = [0u64; SEED_WORDS];
    let hw = crate::arch::hw_seed(&mut words);
    for w in &words[..hw] {
        h.update(&w.to_le_bytes());
    }
    wipe(&mut words);
    jitter(&mut h);
    h.update(&crate::arch::monotonic_ns().to_le_bytes());
    let key = h.finalize().into();
    let quality = if hw > 0 { Quality::Hardware } else { Quality::JitterOnly };
    State { key, quality }
}

/// Times `JITTER_SAMPLES` short memory walks. The walk's indices depend on the previous delta, so
/// the work itself varies with cache and pipeline state.
fn jitter(h: &mut Blake2s256) {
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
    let mut h = Blake2s256::new();
    h.update(state.key);
    let mut word = [0u64; 1];
    if crate::arch::hw_seed(&mut word) > 0 {
        h.update(word[0].to_le_bytes());
    }
    h.update(crate::arch::cycle_counter().to_le_bytes());
    wipe(&mut word);
    let mut key: [u8; 32] = h.finalize().into();

    // Fast key erasure: keystream bytes 0..32 become the next key and are never output; the
    // request gets the bytes after them. The cipher state is wiped on drop (`zeroize`).
    let mut cipher = ChaCha20::new(&key.into(), &[0u8; 12].into());
    wipe(&mut key);
    state.key = [0; 32];
    cipher.apply_keystream(&mut state.key);
    out.fill(0);
    cipher.apply_keystream(out);
    state.quality
}

/// A new key, or none if the generator had no hardware source: nobody could rely on a key that was made from little. The caller wipes it.
pub fn key() -> Option<[u8; 32]> {
    let mut random = [0; 32];
    let quality = fill(&mut random);
    let key = Blake2s256::digest(random).into();
    wipe(&mut random);
    (quality == Quality::Hardware).then_some(key)
}

/// A random value for address-space layout (DOS-228); not for keys, since it does not say how the
/// generator was seeded.
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = fill(&mut b);
    u64::from_le_bytes(b)
}

/// Overwrites `v` with zeros in a way the compiler keeps.
pub fn wipe<T: Copy + Default>(v: &mut [T]) {
    for x in v.iter_mut() {
        // SAFETY: `x` is a valid, aligned, exclusive reference.
        unsafe { core::ptr::write_volatile(x, T::default()) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "selftest")]
/// Self-test: the RFC test vectors through the crates as the kernel builds them (software
/// backend, kernel target), and that two requests differ.
pub fn test_entropy() -> bool {
    use chacha20::cipher::StreamCipherSeek;
    // RFC 7693 Appendix B: BLAKE2s-256("abc").
    let abc: [u8; 32] = Blake2s256::digest(b"abc").into();
    let blake_ok = abc[..8] == [0x50, 0x8C, 0x5E, 0x8C, 0x32, 0x7C, 0x14, 0xE2]
        && abc[24..] == [0x4D, 0x99, 0x9B, 0x4C, 0x86, 0x67, 0x59, 0x82];
    // Multi-block input across the 64-byte boundary: BLAKE2s-256 of 0..=199.
    let mut h = Blake2s256::new();
    let data: [u8; 200] = core::array::from_fn(|i| i as u8);
    h.update(&data[..64]);
    h.update(&data[64..]);
    let long: [u8; 32] = h.finalize().into();
    let long_ok = long[..8] == BLAKE2S_0_199[..];
    // RFC 8439 2.3.2: key 00..1f, nonce 00:00:00:09:00:00:00:4a:00:00:00:00, block counter 1.
    let key: [u8; 32] = core::array::from_fn(|i| i as u8);
    let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
    let mut cipher = ChaCha20::new(&key.into(), &nonce.into());
    cipher.seek(64u32);
    let mut block = [0u8; 64];
    cipher.apply_keystream(&mut block);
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

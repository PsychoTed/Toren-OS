// SPDX-License-Identifier: MIT OR Apache-2.0
//! The weights for changing a sound's rate (`src/resample.rs`): the programs' service has no floating point to work them out.

use std::f64::consts::PI;
use std::path::Path;

/// As in `src/resample.rs`.
const HALF: usize = 32;
const STEPS: usize = 512;
const ONE: f64 = (1 << 24) as f64;
/// The Kaiser window's shape: about 90 dB down outside, which is where 16 bits end.
const SHAPE: f64 = 9.0;

/// The modified Bessel function of the first kind, order 0.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term, mut n) = (1.0, 1.0, 1.0);
    while term > sum * 1e-17 {
        term *= (x / (2.0 * n)).powi(2);
        sum += term;
        n += 1.0;
    }
    sum
}

fn main() {
    let weight = |i: usize| {
        let x = i as f64 / STEPS as f64;
        let window = (1.0 - (x / HALF as f64).powi(2)).max(0.0).sqrt();
        let sinc = if i == 0 {
            1.0
        } else {
            (x * PI).sin() / (x * PI)
        };
        (sinc * bessel(SHAPE * window) / bessel(SHAPE) * ONE).round() as i32
    };
    // One more, for the line between the last two.
    let weights: Vec<i32> = (0..=HALF * STEPS + 1)
        .map(|i| if i < HALF * STEPS { weight(i) } else { 0 })
        .collect();
    let out = std::env::var_os("OUT_DIR").unwrap();
    let text = format!("[i32; {}] = {weights:?}", weights.len());
    std::fs::write(
        Path::new(&out).join("weights"),
        format!("static WEIGHTS: {text};"),
    )
    .unwrap();
    println!("cargo::rerun-if-changed=build.rs");
}

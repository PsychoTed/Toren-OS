# CPU toolkit component spike

**Recommendation.** Adopt tiny-skia for vector rasterization, Taffy for
flex layout, and Cosmic Text with Swash for text shaping and glyph
rasterization. Use AccessKit's core schema as a reference
for GUI-043 until Toren has a security and transport contract for semantic
tree updates. The benchmark crate is standalone.

## Results

Each row changes one part of a complete 800 × 600 headless frame. The
light scene clears the surface, paints three opaque cards, and draws one
English line. The page paints 200 opaque rectangles and draws 26 lines of
English text. The baseline uses the toolkit's bitmap font. Cosmic Text
shapes the same strings with a fresh layout each frame and Swash uses a
warm glyph cache. Font loading is outside the timer.

The Taffy variant computes one flex row for the repeated rectangles.
AccessKit builds and labels a node for each rectangle. The page includes
one 1,920,000-byte RGBA copy after presentation into a preallocated buffer.
Each page run also measures that copy in isolation. The light scene keeps
the original no-copy presentation path.

| Variant | Stripped ELF | Added bytes | Light median / p95 | Page median / p95 | Copy-only median |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | 395,744 B | — | 25.30 / 46.35 µs | 0.629 / 0.797 ms | 33.30 µs |
| tiny-skia 0.11.4 | 650,688 B | 254,944 B | 26.95 / 41.48 µs | 0.659 / 0.767 ms | 33.17 µs |
| Cosmic Text 0.19.0 + Swash 0.2.9 | 3,067,352 B | 2,671,608 B | 38.68 / 70.92 µs | 1.189 / 1.456 ms | 28.21 µs |
| Taffy 0.9.2 | 475,272 B | 79,528 B | 26.99 / 40.90 µs | 0.608 / 0.697 ms | 32.48 µs |
| AccessKit 0.21.1 | 401,960 B | 6,216 B | 25.77 / 47.45 µs | 0.626 / 0.852 ms | 33.34 µs |
| Combined | 3,394,280 B | 2,998,536 B | 41.90 / 61.83 µs | 1.295 / 1.556 ms | 33.23 µs |

The text variant adds about 0.56 ms to the median page frame. The isolated
copy takes 28–34 µs across the runs. The page exposes the text cost clearly.
Retain the bitmap path for simple boot or diagnostic text, and measure
cold-cache and multilingual workloads before setting a toolkit performance
budget. The small differences for raster, layout and accessibility are
within the spread of this host run.

Linux x86-64 with rustc 1.100.1 on an AMD EPYC 9V45, pinned to one logical
CPU. Each measurement uses 300 frames after 30 warmups. The frame timings
include acquire, commit, present and release. The rectangles are
pixel-aligned. Complex paths, fractional antialiasing, accessibility
adapters and Toren IPC are outside this measurement. ELF sizes are for the
stripped Linux harness, with external font files.

## Freestanding support and licenses

The crate's library target compiled with all four candidates for
`x86_64-unknown-none`. The measurement executable uses Linux `std` for its
clock, font file reads and image output.

| Candidate | Allocator and platform requirements | Locked license result |
| --- | --- | --- |
| tiny-skia | `no_std` + `alloc` with `no-std-float`. Default PNG I/O and SIMD features disabled. Draws directly into the headless buffer. | BSD-3-Clause, selected graph passes. |
| Cosmic Text + Swash | `no_std` + `alloc` with `no_std,swash`. Application supplies font bytes and a locale. Host discovery, fontconfig and memory-mapped fonts are default/std features and were disabled. For comparison, older Cosmic Text 0.14.2 failed the freestanding render build with missing `Box` imports. | Core MIT/Apache. Selected graph passes. The locked renderer enables a host-side derive that depends on `unicode-ident` and mandates Unicode-3.0, which is now on the allowlist. Select Apache-2.0 for dual-licensed `self_cell`. |
| Taffy | `no_std` + `alloc` with `alloc,flexbox,taffy_tree`. No host calls in the selected layout path. | MIT, selected graph passes, including Zlib for `slotmap`. |
| AccessKit | Core `no_std` + `alloc` with default features disabled. The sample measures building a tree update. Desktop adapters, OS accessibility IPC and serialization are outside the build. | MIT/Apache core and Chromium BSD portions. Selected graph passes. |

The four locked graphs pass the spike's license check. No required GPL,
LGPL or MPL license appeared. Unicode-3.0 is an OSI-approved permissive
license and is allowed by both the repository and spike policies. See
[THIRD_PARTY_NOTICES](../../THIRD_PARTY_NOTICES.md) for the Unicode and
dual-license details. The baseline bitmap asset and external fixture
fonts use SIL OFL 1.1, separately from the Rust dependency licenses.

## Golden and reproduction

![Headless 800 × 600 golden with text, Arabic, two color emoji and three cards](gui-components-golden.png)

The golden adds an Arabic and color emoji line to the combined frame.
The harness checks for missing glyph IDs. The checked-in PNG is an RGB
conversion of pixels read back after presenting through Toren's
`Headless` backend.

```sh
repo=$PWD
spike=gui/research/components
export GUI_SPIKE_FONT_DIR=/usr/share/fonts/truetype/noto
taskset -c 0 "$spike/measure.sh" /tmp/gui-components-golden.ppm
cargo check --manifest-path "$spike/Cargo.toml" --locked --lib --all-features \
  --target x86_64-unknown-none
for feature in raster text layout accessibility; do
  cargo deny --manifest-path "$spike/Cargo.toml" --locked --features "$feature" \
    --config "$repo/$spike/deny.toml" check licenses
done
magick /tmp/gui-components-golden.ppm -strip -define png:exclude-chunks=all \
  PNG24:/tmp/gui-components-golden.png
sha256sum /tmp/gui-components-golden.ppm
```

The PPM SHA-256 is
`94278103f35c509bb8842972c0499431c13a4a2fc012e5efe3628ffba7b73bab`.
Use any available CPU in place of CPU 0. ImageMagick 6 uses `convert`.

Fixture inputs from Debian `fonts-noto-core` 20201225-2 and
`fonts-noto-color-emoji` 2.051-0+deb13u1:

| Font file | SHA-256 |
| --- | --- |
| `NotoSans-Regular.ttf` | `89c3c497f618fdaa0b2d1e98fef93582f28c71debd2c4a8cdf41f190ced2909d` |
| `NotoSansArabic-Regular.ttf` | `504d7407d86875acf7d04dfaa0fd7524d0b8797723bc4aa18022f29db25b0b6e` |
| `NotoColorEmoji.ttf` | `dac5c27651082d6c53dab5081f50d2022ddf6877d730fa919cf6a4fc2af22de0` |

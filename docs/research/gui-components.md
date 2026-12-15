# CPU toolkit component spike

**Recommendation.** Adopt tiny-skia for vector rasterization and Taffy for
flex layout. Use Cosmic Text with Swash as a reference until the locked text
graph meets the license policy. Use AccessKit's core schema as a reference
for GUI-043 until Toren has a security and transport contract for semantic
tree updates. The benchmark crate is standalone.

## Results

Each row changes one part of a complete 800 × 600 headless frame. The
baseline clears the surface, paints three opaque rectangular cards, and draws
one English line with the toolkit's current bitmap font. Layout rebuilds a
four-node flex tree. Accessibility builds a four-node update with labels,
bounds and focus, alongside baseline painting. The text variant shapes the
same line at 24 px and rasterizes it with Swash, with a warm glyph cache and
fresh layout per frame. Font loading is outside the timer.

| Variant and version | Stripped ELF | Added vs baseline | Median frame | p95 frame | Recommendation |
| --- | ---: | ---: | ---: | ---: | --- |
| Baseline | 374,400 B | — | 25.09 µs | 32.40 µs | Reference |
| tiny-skia 0.11.4 | 631,272 B | 256,872 B | 26.52 µs | 27.70 µs | **Adopt** for paths and AA. Keep the existing simple fill path for opaque rectangles. |
| Cosmic Text 0.19.0 + Swash 0.2.9 | 3,059,360 B | 2,684,960 B | 38.95 µs | 52.80 µs | **Reference only** under the strict allowlist. The size and font working set also merit a separate review. |
| Taffy 0.9.2 | 454,584 B | 80,184 B | 26.89 µs | 31.57 µs | **Adopt** with the flex-only features measured here. |
| AccessKit 0.21.1 | 381,440 B | 7,040 B | 25.51 µs | 30.94 µs | **Reference only** for semantic node design. Revisit adopting the core when the transport and client isolation rules are defined. |
| Combined | 3,387,128 B | 3,012,728 B | 43.50 µs | 61.65 µs | Measurement only |

One Linux x86-64 run on an AMD EPYC 9V45, pinned to one logical CPU, with
rustc 1.100.1 and stripped release builds. The sample is 300 frames after
30 warmups, including headless acquire, commit, present and release.
Microsecond differences on this host are indicative. The simple rects are
pixel-aligned, so this timing does not characterize complex paths,
fractional AA edges, cold font caches, accessibility adapters, or Toren
IPC. File sizes measure these Linux executables, including the measurement
code. Font files are external to the ELF.

## Freestanding support and licenses

The crate's library target compiled with all four candidates for
`x86_64-unknown-none`. The measurement executable uses Linux `std` for its
clock, font file reads and image output.

| Candidate | Allocator and platform requirements | Locked license result |
| --- | --- | --- |
| tiny-skia | `no_std` + `alloc` with `no-std-float`. Default PNG I/O and SIMD features disabled. Draws directly into the headless buffer. | BSD-3-Clause, selected graph passes. |
| Cosmic Text + Swash | `no_std` + `alloc` with `no_std,swash`. Application supplies font bytes and a locale. Host discovery, fontconfig and memory-mapped fonts are default/std features and were disabled. For comparison, older Cosmic Text 0.14.2 failed the freestanding render build with missing `Box` imports. | Core MIT/Apache. The locked renderer enables a host-side derive that depends on `unicode-ident` and mandates Unicode-3.0, which fails the requested allowlist. Select Apache-2.0 for dual-licensed `self_cell`. |
| Taffy | `no_std` + `alloc` with `alloc,flexbox,taffy_tree`. No host calls in the selected layout path. | MIT, selected graph passes, including Zlib for `slotmap`. |
| AccessKit | Core `no_std` + `alloc` with default features disabled. The sample measures building a tree update. Desktop adapters, OS accessibility IPC and serialization are outside the build. | MIT/Apache core and Chromium BSD portions. Selected graph passes. |

No required GPL, LGPL or MPL license appeared in the measured graphs.
`self_cell` advertises GPL as an alternative to Apache-2.0, documented in
[THIRD_PARTY_NOTICES](../../THIRD_PARTY_NOTICES.md). The strict allowlist and
resolved versions are in the spike directory. Repository CI accepts Zlib for
`slotmap` and already has a Unicode-3.0 exception for `unicode-ident`. The
spike uses its stricter adoption check separately. The baseline bitmap asset
and external fixture fonts use SIL OFL 1.1, separately from the Rust
dependency licenses.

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
The strict license check is expected to fail for the text feature.

Fixture inputs from Debian `fonts-noto-core` 20201225-2 and
`fonts-noto-color-emoji` 2.051-0+deb13u1:

| Font file | SHA-256 |
| --- | --- |
| `NotoSans-Regular.ttf` | `89c3c497f618fdaa0b2d1e98fef93582f28c71debd2c4a8cdf41f190ced2909d` |
| `NotoSansArabic-Regular.ttf` | `504d7407d86875acf7d04dfaa0fd7524d0b8797723bc4aa18022f29db25b0b6e` |
| `NotoColorEmoji.ttf` | `dac5c27651082d6c53dab5081f50d2022ddf6877d730fa919cf6a4fc2af22de0` |

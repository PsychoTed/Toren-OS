# Third-party code and licenses

Toren OS is licensed under MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE). The following
third-party components are used:

|Component|Version|License|How it is used|
|-|-|-|-|
|[Limine](https://github.com/limine-bootloader/limine)|11.x (branch `v11.x-binary`)|BSD-2-Clause|Bootloader. Fetched during build to `vendor/limine` and placed in the ISO file|
|[noto-sans-mono-bitmap](https://crates.io/crates/noto-sans-mono-bitmap)|0.4.0|The crate: MIT OR Apache-2.0. The font Noto Sans Mono: SIL Open Font License 1.1|Console font, baked into the kernel, and deterministic text in the GUI toolkit|
|[linked\_list\_allocator](https://crates.io/crates/linked_list_allocator)|0.10.6|Apache-2.0 OR MIT|Heap allocator in the kernel|
|[sha2](https://crates.io/crates/sha2) (RustCrypto) with `digest`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cfg-if`|0.11.3|MIT OR Apache-2.0|SHA-384 checksums in the TFS library (`tfs/`)|

The standalone Linux GUI demo links to system SDL2 (Zlib). It uses
[rust-sdl2](https://crates.io/crates/sdl2) 0.38.0 (MIT), `sdl2-sys` 0.38.1
(MIT AND Zlib), and their Cargo-locked transitive dependencies: `bitflags`,
`cfg-if`, `lazy_static`, and `libc` (MIT OR Apache-2.0) and `version-compare`
(MIT).

Used only during development and not shipped: QEMU (GPL-2.0), OVMF/EDK II (BSD-2-Clause-Patent),
xorriso (GPL-3.0), the Rust toolchain (MIT OR Apache-2.0), proptest (MIT OR Apache-2.0, tests in `tfs/` and `gui/`).

The list is updated when dependencies change (`cargo tree` and `Cargo.lock` are the source of truth). Full
license texts for Limine and Noto Sans Mono must accompany the ISO file (open item for v0.3).


# Third-party code and licenses

Toren OS is licensed under MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE). The following
third-party components are used:

|Component|Version|License|How it is used|
|-|-|-|-|
|[Limine](https://github.com/limine-bootloader/limine)|11.x (branch `v11.x-binary`)|BSD-2-Clause|Bootloader. Fetched during build to `vendor/limine` and placed in the ISO file. An ISO for Secure Boot has the binary release 12.12.0 instead (`vendor/limine-12.12.0`)|
|[uefi](https://crates.io/crates/uefi) (rust-osdev, with `uefi-raw`, `uefi-macros`, `uguid`, `ptr_meta`, `bitflags`, `bit_field`, `log`, [`ucs2`](https://crates.io/crates/ucs2) 0.3.3)|0.42.0|MIT OR Apache-2.0, `ptr_meta` MIT, `ucs2` MPL-2.0 (used unchanged; its source is at the link)|UEFI calls in the program that starts a disk with Secure Boot, and in "Start Toren OS from the disk" on every ISO (`boot/selector`)|
|[noto-sans-mono-bitmap](https://crates.io/crates/noto-sans-mono-bitmap)|0.4.0|The crate: MIT OR Apache-2.0. The font Noto Sans Mono: SIL Open Font License 1.1|Console font, baked into the kernel, and deterministic text in the GUI toolkit|
|[linked\_list\_allocator](https://crates.io/crates/linked_list_allocator)|0.10.6|Apache-2.0 OR MIT|Heap allocator in the kernel|
|[sha2](https://crates.io/crates/sha2) (RustCrypto) with `digest`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cfg-if`|0.11.3|MIT OR Apache-2.0|SHA-384 checksums in the TFS library (`tfs/`)|
|[aes-gcm-siv](https://crates.io/crates/aes-gcm-siv), [hkdf](https://crates.io/crates/hkdf), [argon2](https://crates.io/crates/argon2) (RustCrypto, with `aes`, `polyval`, `aead`, `blake2` and their helpers), [zeroize](https://crates.io/crates/zeroize)|0.12, 0.13, 0.6, 1.8|MIT OR Apache-2.0|Block encryption, key derivation and password key slots in `tfs/`|
|[slh-dsa](https://crates.io/crates/slh-dsa), [ml-dsa](https://crates.io/crates/ml-dsa) (RustCrypto, with `shake`, `signature`, `module-lattice`, `pkcs8` and their helpers)|0.2.0, 0.1.3|MIT OR Apache-2.0|The two signatures of an update file (`user/toren-update`, used by `user/updater` and `tools/sign-update`)|
|[blake2](https://crates.io/crates/blake2) and [chacha20](https://crates.io/crates/chacha20) (RustCrypto, with `digest`, `cipher`, `inout`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cmov`, `ctutils`, `cfg-if`, `zeroize`)|0.11.0, 0.10.2|MIT OR Apache-2.0|The kernel's random generator (`kernel/src/entropy.rs`): BLAKE2s-256 seeding, ChaCha20 output, software backend only|
|[chacha20poly1305](https://crates.io/crates/chacha20poly1305) (RustCrypto, with `aead`, `poly1305`, `universal-hash`)|0.11.0|MIT OR Apache-2.0|The kernel's encryption of memory on the swap partition (`kernel/src/mm/stow.rs`), software backend only|
|[lz4_flex](https://crates.io/crates/lz4_flex)|1.0.1|MIT|The kernel's compression of memory that programs do not use (`kernel/src/mm/stow.rs`), with the safe encoder and decoder|
|[blake3](https://crates.io/crates/blake3)|1.8|CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception|Block checksums in `tfs/`|
|[ext4-view](https://crates.io/crates/ext4-view)|1.0.0|MIT OR Apache-2.0|Reading ext2/3/4 in `user/foreign-fs` (with `bitflags`, `crc`, `crc-catalog`)|
|[ntfs](https://crates.io/crates/ntfs) (Colin Finck)|0.4.0, vendored and patched (see below)|MIT OR Apache-2.0|Reading NTFS in `user/foreign-fs` (with `binrw` and `binrw_derive` 0.11.3 (MIT), `nt-string`, `arrayvec`, `derive_more` (MIT), `displaydoc`, `enumn`, `memoffset` (MIT), `strum_macros` (MIT), `widestring`)|
|[hadris-fat](https://crates.io/crates/hadris-fat)|2.5.0|MIT|Reading FAT12/16/32 in `user/foreign-fs` (with `hadris-common`, `hadris-fixed`, `hadris-io`, `hadris-macros`, `hadris-path` (MIT), `embedded-io`, `bytemuck`, `chrono`, `heapless`, `spin` (MIT), `zerocopy`)|
|[Noto Sans](https://github.com/notofonts/latin-greek-cyrillic) Regular (Google, Noto project)|TTF in `assets/fonts/`|SIL Open Font License 1.1 (`assets/fonts/OFL.txt`)|Default app font: the boot module `font-regular.ttf`, which all apps read, and embedded in tests built with the `toren-gui` feature `bundled-font`|
|Noto Sans Bold, from the same project|TTF in `assets/fonts/`|SIL Open Font License 1.1 (`assets/fonts/OFL.txt`)|In the system image, for titles and headings in apps. Titles of windows: `gui-control-server` contains the outlines of its Latin, Greek and Cyrillic letters|
|[Cosmic Text](https://crates.io/crates/cosmic-text) with [Swash](https://crates.io/crates/swash), `fontdb`, `rustybuzz`, `ttf-parser`, `unicode-*` and their helpers|0.19.0, 0.2.9|MIT OR Apache-2.0 (helpers listed in `gui/Cargo.lock`; `self_cell` used under Apache-2.0; `unicode-ident` adds Unicode-3.0)|Text shaping and glyph rendering in the app toolkit (`toren-gui` feature `app`); `skrifa`, which Swash uses, also reads Noto Sans Bold when `gui-control-server` is built|
|[tiny-skia](https://crates.io/crates/tiny-skia) and `tiny-skia-path`, with `arrayref` (BSD-2-Clause), `arrayvec`, `bytemuck`, `log`, `libm` (MIT), `strict-num` (MIT)|0.12.0|BSD-3-Clause|Rasterizing the app toolkit's `canvas` (`toren-gui` feature `app`, `no-std-float`)|
|[acpi](https://crates.io/crates/acpi) (rust-osdev)|7.0.0-pre2, vendored and patched (see below)|MIT OR Apache-2.0|AML interpreter in `user/acpi-server`|
|[smoltcp](https://crates.io/crates/smoltcp) with `managed` (0BSD), `heapless`, `hash32`, `byteorder`, `bitflags`, `cfg-if` (MIT OR Apache-2.0 or as listed in `user/Cargo.lock`)|0.14.0|0BSD|The network protocols in `user/net-service`|
|[rustls](https://crates.io/crates/rustls) with `rustls-pki-types`, `once_cell`, `subtle`, [rustls-webpki](https://crates.io/crates/rustls-webpki) (ISC) and `untrusted` (ISC)|0.23.49, 0.103.17|Apache-2.0 OR ISC OR MIT|TLS in `user/toren-tls`|
|[serde_json](https://crates.io/crates/serde_json) with `serde_core`, `itoa` (MIT OR Apache-2.0), `zmij` (MIT) and `memchr` (Unlicense OR MIT)|1.0.157|MIT OR Apache-2.0|Reading the weather service's answer in `user/toren-weather`|
|[webpki-roots](https://crates.io/crates/webpki-roots)|1.0.12|CDLA-Permissive-2.0|Mozilla's list of certificate authorities, in `user/toren-tls`|
|[aes-gcm](https://crates.io/crates/aes-gcm), [hmac](https://crates.io/crates/hmac), [p256](https://crates.io/crates/p256), [p384](https://crates.io/crates/p384), [rsa](https://crates.io/crates/rsa) (RustCrypto, with `sha2` and their helpers, listed in `user/Cargo.lock`)|0.11.1, 0.13.0, 0.14.0, 0.14.0, 0.10.0|MIT OR Apache-2.0|Encryption and signature checks in `user/toren-tls`, and `rsa` in `user/toren-flatpak`|
|[lzma-rust2](https://crates.io/crates/lzma-rust2), without its `optimization` feature|0.27.0|Apache-2.0|Unpacks parts of apps in `user/toren-flatpak`|
|[x25519-dalek](https://crates.io/crates/x25519-dalek) and [curve25519-dalek](https://crates.io/crates/curve25519-dalek)|3.0.0, 5.1.0|BSD-3-Clause|Key exchange in `user/toren-tls`|
|[libcrux-ml-kem](https://crates.io/crates/libcrux-ml-kem) (Cryspen) with `libcrux-sha3` and its other parts|0.0.13|Apache-2.0|Post-quantum key exchange in `user/toren-tls`|
|[rhai](https://crates.io/crates/rhai) with `rhai_codegen`, `ahash`, `hashbrown`, `compact_str`, `smallvec`, `thin-vec`, `num-traits`, `libm` (MIT), `bitflags`, `once_cell`, `no-std-compat` (MIT), `core-error`, `foldhash` (Zlib), `const-random` and `tiny-keccak` (CC0-1.0, build time only) and their helpers|1.27.0|MIT OR Apache-2.0 (helpers listed in `user/Cargo.lock`; `smartstring` (MPL-2.0) is a dependency but not linked, ADR-0040)|The Rhai script engine in `user/rhai-runner`; `tools/rhai-api` builds it for the host with `std`, `metadata` and `serde_json` to write `docs/RHAI_API.md`|
|[linux-raw-sys](https://crates.io/crates/linux-raw-sys) (Bytecode Alliance)|0.12.1|MIT OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception|Linux constants and structure layouts in `linux/`|
|The recommended up-case table of the [exFAT file system specification](https://learn.microsoft.com/en-us/windows/win32/fileio/exfat-specification) (Microsoft)|table checksum `E619D30D`|Published in the specification for every implementation to use|Written into each new exFAT file system, `user/fat-format/src/upcase.bin`|
|[BIP-39 English word list](https://github.com/bitcoin/bips/blob/master/bip-0039/english.txt) (Palatinus, Rusnak, Voisine, Bowe)|SHA-256 `2f5eed53…24dbda`|MIT|Recovery key words and passphrase suggestions, `tfs/src/bip39-english.txt`|

An image also carries the driver VM's guest: Linux, `wpa_supplicant` with its libraries and firmware from Marvell, Realtek, MediaTek, Qualcomm Atheros, Broadcom, Cypress and Intel, programs of their
own that are not part of Toren. Their licenses are in `licenses/driver-vm.txt` on the image, and their source is published with
them ([tools/driver-vm/licenses.txt](tools/driver-vm/licenses.txt)).
The driver package for NVIDIA's cards is not in an image. It is published beside Toren in the same way, with Linux, Mesa, virglrenderer, libraries of Ubuntu's and NVIDIA's firmware
([tools/driver-vm/licenses-graphics.txt](tools/driver-vm/licenses-graphics.txt)).

`tools/x11` builds the X server for apps ([ADR-0077](docs/adr/0077-windows-of-x11-programs.md)): Xwayland (MIT) and
xwayland-satellite (MPL-2.0), unchanged programs of their own. An image carries both. Their licenses are in `licenses/x11.txt` on the image, and
their source is published with them.

An image can also carry Linux apps for the installer to put on the disk ([docs/INSTALLER.md](docs/INSTALLER.md), "Apps that come
with Toren"): Flathub's packages of Wine (`org.winehq.Wine`, LGPL-2.1-or-later), of its parts Wine Mono
(`org.winehq.Wine.mono-user`: MIT, LGPL, GPL, MPL and others) and Wine Gecko (`org.winehq.Wine.gecko-user`: MPL), and of what it needs
(`org.freedesktop.Platform`, about 340 programs and libraries under their own licenses, among them the GPL and the LGPL), with its Mesa
(`org.freedesktop.Platform.GL.default`: MIT, and LLVM under Apache-2.0 with the LLVM exception). They
are unchanged programs of their own, and no part of Toren is linked with them. Whoever builds an image gets them from Flathub;
of the builds on GitHub only a release passes them on. **Whoever gives such an image to others has to give the source of
exactly those versions with it.** Flathub has Wine's (`runtime/org.winehq.Wine.Sources`), but for Mono and Gecko
that has only the finished files, and their source is at WineHQ. For the runtime there is no such
package: the parts and where each comes from are in its `/usr/manifest.json`. `tools/app-bundle/sources.py` collects all of it, checked
against the manifests, and a release with Wine has it beside the ISO ([docs/RELEASE.md](docs/RELEASE.md)).

The standalone Linux GUI demo links to system SDL2 (Zlib). It uses
[rust-sdl2](https://crates.io/crates/sdl2) 0.38.0 (MIT), `sdl2-sys` 0.38.1
(MIT AND Zlib), and their Cargo-locked transitive dependencies: `bitflags`,
`cfg-if`, `lazy_static`, and `libc` (MIT OR Apache-2.0) and `version-compare`
(MIT).

Used only during development and not shipped: QEMU (GPL-2.0), OVMF/EDK II (BSD-2-Clause-Patent),
xorriso (GPL-3.0), the Rust toolchain (MIT OR Apache-2.0), proptest (MIT OR Apache-2.0, tests in `tfs/`, `gui/`, `user/` and `linux/`), `libc` (MIT OR Apache-2.0, tests in `linux/`),
musl (MIT, linked into the test programs of `linux/`), BusyBox (GPL-2.0, run by the tests of `linux/`), Weston's example programs (MIT, run by the tests of `linux/wayland/`), `dbus-daemon` and `dbus-send` (AFL-2.1 or GPL-2.0-or-later) and `gdbus` (LGPL-2.1-or-later, all three run by the tests of `linux/bus/`).

The list is updated when dependencies change (`cargo tree` and `Cargo.lock` are the source of truth). The full
license texts are on every ISO, in `licenses/toren.txt` (`tools/licenses.py`).


## polyval (disk encryption in `tfs-server`)

Version 0.7.3, Apache-2.0 OR MIT (RustCrypto Developers). Published source: https://crates.io/crates/polyval/0.7.3,
repository https://github.com/RustCrypto/universal-hashes. Upstream commit: `b69f449b165afe7a0dcfe076a2572098f2f0a17f`.
SHA-256 of the published archive: `f0fa31d631f2b2cb2a544d0aa321ce847a94764d701ca2becc411138b93d49cd`.
The licenses are in `user/third_party/polyval/LICENSE-MIT` and `LICENSE-APACHE`.

Why vendored: it uses the processor's instructions only together with AVX, which Toren does not give programs (ADR-0060).

### Local patches against upstream 0.7.3

| Files | Local change | Why |
| --- | --- | --- |
| `src/backend/intrinsics/x86.rs` | `clmul` asks for `pclmulqdq` without `avx`, and so do the functions that use it | They use no AVX instruction of their own, only its encoding |
| `src/lib.rs` | Allow `x86_softfloat_sse` for `target_os = "none"` | Registry crates get only a warning for it, and a crate in the tree an error |
| `Cargo.toml`, `benches/`, `Cargo.toml.orig`, `.cargo_vcs_info.json` (the last three removed) | No benchmark | Not used |

## acpi (AML interpreter in `acpi-server`)

Version 7.0.0-pre2, MIT OR Apache-2.0 (Isaac Woods and the rust-osdev contributors). Published
source: https://crates.io/crates/acpi/7.0.0-pre2, repository https://github.com/rust-osdev/acpi.
Upstream commit: `fe99341441dd8f914e93be5ebf583cbc0d5d9759`.
SHA-256 of the published archive: `5ea29996baf40c2ea61ac0aa2494a57366872be3316ad5bfc57fe174b320939e`.
The licenses are in `user/third_party/acpi/LICENCE-MIT` and `LICENCE-APACHE`. Its dependencies
(`bit_field`, `bitflags`, `byteorder`, `lock_api`, `log`, `pci_types`, `smallvec`, `spinning_top`,
`static_assertions` and theirs) are MIT and/or Apache-2.0, pinned in `user/Cargo.lock`.

Why vendored: every published version with the AML interpreter needs a nightly compiler, and
6.1.1 (the latest stable release) panics on I2C serial-bus resource descriptors (ADR-0035).

### Local patches against upstream 7.0.0-pre2

Paths are relative to `user/third_party/acpi/`. Recheck every patch and rerun
`tools/acpi-corpus.sh` when updating. Upstreaming the first three would remove them.

| Files | Local change | Why |
| --- | --- | --- |
| `Cargo.toml`, `rust-toolchain.toml` (removed), `tests/` (removed), `Cargo.toml.orig`/`.cargo_vcs_info.json` (removed) | No workspace, dev-dependencies or tests; `public = true` removed from dependencies; SPDX `MIT OR Apache-2.0` for the old `MIT/Apache-2.0` | Build as a plain path dependency on stable Cargo |
| `src/lib.rs`, `src/platform/` (removed) | Drop `#![feature(allocator_ext)]` and the `platform` module | `platform` is the only user of the nightly allocator API; Toren parses the static tables in the kernel |
| `src/aml/mod.rs` | Remove `Interpreter::new_from_platform` and the imports only it used | Depends on `platform`; `acpi-server` loads tables itself |
| `src/lib.rs`, `src/aml/mod.rs` | New provided method `Handler::check_native_access`, called before every SystemMemory, SystemIO and PCI configuration field read or write | Upstream's native accesses cannot fail; the host must be able to refuse or count them |
| `src/aml/mod.rs` | `registers` is `Option<Arc<FixedRegisters>>`; the global-lock release only signals when present | `FixedRegisters::new` maps FADT registers, which `acpi-server` has no access to |
| `src/aml/mod.rs` | Skip `ConnectField` entries in field lists instead of `todo!()` | Upstream panicked on 16 of 397 laptop dumps (GPIO and serial-bus fields) |
| `src/aml/mod.rs` | The interpreter loop's body is `Interpreter::step`; new `Interpreter::load_table_continue` skips a term that fails (whole `Scope`/`Device`/`If`/`Field`... by package length, else the rest of its block), leaves any method it called and goes on, returning the skipped errors; `BlockKind` is `Clone` | ACPICA does the same since 2018; upstream stopped the whole table at the first unresolved name (Surface Pro 2: the DSDT, and then an SSDT that needed it). Corpus: all tables load on 394 of 397 dumps (was 275) |
| `src/aml/mod.rs` | `pci_address_for_device` returns an error for a device over 31 or a function over 7 | `PciAddress::new` panicked on them (`_INI` of a Dell Inspiron 3558) |
| `src/aml/namespace.rs` | `add_level` turns a level that a `Scope` created into the `Device` (or processor, power resource, thermal zone) that a later table defines there | With loads going on past errors, an SSDT's `Scope` that came before the defining table hid the device from the namespace walk |
| `rustfmt.toml` | Replaced by `disable_all_formatting = true` | Keep upstream formatting under `cargo fmt --all` |

## ntfs (reading NTFS in `foreign-fs`)

Version 0.4.0, MIT OR Apache-2.0 (Colin Finck). Published source: https://crates.io/crates/ntfs/0.4.0,
repository https://github.com/ColinFinck/ntfs. Upstream commit: `3110cafc0440a84f2593b5d3691e0b23b68ccb8f`.
SHA-256 of the published archive: `26fe2140f3b6eef2648fa331ca7af7652da1bf3bb84f715878bf50f2f8f03c38`.
The licenses are in `user/third_party/ntfs/LICENSE-MIT` and `LICENSE-APACHE`.

Why vendored: it panics on damaged volumes (DOS-282), and there is no release after 0.4.0 (2023).

### Local patches against upstream 0.4.0

Paths are relative to `user/third_party/ntfs/`; each patch has a comment that begins with "Toren:". Recheck
them and rerun the tests of `user/foreign-fs` with `DAMAGED_CASES=20000` when updating. Upstreaming would remove them.

| Files | Local change | Why |
| --- | --- | --- |
| `src/index_entry.rs` | Refuse an index entry shorter than its header | Its getters read past the end |
| `src/attribute.rs` | Refuse an attribute without room for the header fields that are read | The same, for an attribute at the end of its record |
| `src/index_record.rs`, `src/structured_values/index_root.rs` | Refuse entries that begin after their end; sizes are added without overflow | Slices with the end before the start |
| `src/index_record.rs`, `src/boot_sector.rs`, `src/record.rs` | A file or index record is at most 64 KiB, and an index record holds its headers | Up to 4 GiB was allocated on the disk's word |
| `src/index.rs`, `src/error.rs` | An index has at most 32 levels (new error `IndexTooDeep`) | A subnode that points to itself, kept in memory once per level |
| `src/record.rs`, `src/attribute_value/non_resident.rs` | Two sums of numbers from the disk cannot overflow | Toren builds with overflow checks |
| `src/error.rs` | Any error from `binrw` becomes an I/O error | A failed read inside a structure reached `unreachable!` |
| `src/index_record.rs`, `src/structured_values/` (three files) | `<'_>` in four signatures | A warning in current Rust |
| `Cargo.toml`, `examples/`, `img/`, `testdata/`, `.github/`, `Cargo.lock`, `Cargo.toml.orig` (all but the first removed) | No example, dev-dependencies or test images | Not used; `user/foreign-fs` has the tests |
| `rustfmt.toml` | New, `disable_all_formatting = true` | Keep upstream formatting under `cargo fmt --all` |

## x86_vcpu (virtual machines in the kernel)

Version 0.7.1, Apache-2.0. Published source: https://crates.io/crates/x86_vcpu/0.7.1.
Upstream commit: `d64451917eb513f3737f7366637cd1e8504b0f84`.
SHA-256 of the published archive: `afb2c147b67bf5ad46522480d38b45d84977b47b835a692e8635801d9c7e94e3`.
The license is in `kernel/third_party/x86_vcpu/LICENSE`.

### Local patches against upstream 0.7.1

Paths below are relative to `kernel/third_party/x86_vcpu/`. Recheck every
patch and rerun the Intel and AMD guest tests when updating this dependency.

| Files | Local change |
| --- | --- |
| `Cargo.toml` | Select `x86_64` with `instructions` and without its default nightly-only features. Add the opt-in `toren-test-probes` feature. |
| `src/vmx/instructions.rs`, `src/vmx/structs.rs`, `src/vmx/vmcs.rs` | Keep EPT accessed/dirty disabled, choose a supported INVEPT scope, and capture the instruction status immediately. Regressions cover EPT without accessed/dirty support. |
| `src/types.rs`, `src/xstate.rs` | Report rejected extended-state writes and intercepted guest exceptions. Limit guest XCR0 to legacy x87/SSE, clear guest XSS, and share the CPUID leaf 1 extended-state mask. |
| `src/vmx/vcpu.rs` | Hide extended state from CPUID, keep OSXSAVE clear in the normal guest, reject writes that enable it and reject XSETBV. Report intercepted exceptions and return control-register errors to the caller. Do not enable guest XSAVES/XRSTORS. Classify guest CPU modes using VMCS guest EFER (DOS-053). |
| `src/svm/vcpu.rs` | Apply the same extended-state policy via SVM intercepts, including masking AMD XOP and FMA4 and reporting intercepted exceptions. |
| `src/runtime.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | Add feature-gated hooks for a fixed guest test. Start the fixture with OSXSAVE and XCR0 limited to x87/SSE, keep XSETBV trapped, and advance past the instruction only after confirming the XSETBV exit. The fixture then reads XCR0 back inside the guest. |
| `src/vmx/percpu.rs`, `src/svm/percpu.rs`, `src/xstate.rs` | Leave host OSXSAVE policy to Toren, which scopes it to vCPU setup and entry using the pinned-control API (DOS-061). |
| `src/vmx/vcpu.rs` | Refresh the VMCS host CR0 and CR4 fields before every VMX entry (DOS-062). |
| `src/vmx/vcpu.rs`, `src/runtime.rs` | Refresh VMCS host controls before pending-event injection. Expose a feature-gated HOST_CR4 readback for the extended guest test (DOS-063). |
| `src/lib.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | Start a guest in 64-bit mode with paging on (`long_mode_cr3`). |
| `src/svm/vcpu.rs` | Read the long-mode bit of CS where the VMCB keeps it (DOS-236). Flush the whole TLB on CPUs that cannot flush by ASID. |
| `src/msr.rs`, `src/runtime.rs`, `src/svm/*`, `src/vmx/*` | A guest reaches only the MSRs that are swapped for it; every other access leaves the guest and is answered or refused by the caller. `INVD` and `WBINVD` do nothing, `MONITOR`, `MWAIT`, `RDPMC` and AMD's `INVLPGA`, `RDPRU` and `RSM` give #UD (DOS-244). A VMX triple fault is reported as a shutdown. |
| `src/cpuid.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | One list of the CPUID leaves a guest sees, for both backends; everything else reads as zero. It names KVM as the hypervisor, offers the TSC deadline timer and hides features whose MSRs are refused. |
| all of `src/` | `x86_vlapic` is removed: APIC MSRs leave the guest, no APIC page exists, and the host answers. On Intel, CR8 is intercepted and does nothing. |
| `src/svm/vcpu.rs`, `src/vmx/vcpu.rs`, `src/vmx/vmcs.rs` | AMD: do not intercept CR3 writes or RDTSC, decode control-register writes without decode assists, use the real length of the instruction on both. Give #UD to the guest unless asked to intercept it. An unknown exit reason or vector 0 is an error, not a panic. |
| `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | A finished instruction ends the interrupt shadow of STI and MOV SS. |
| `src/vmx/vcpu.rs`, `src/pending_event.rs`, `src/lib.rs` | A virtual CPU can move to another CPU between runs: `bind` sets the EPT pointer and flushes, and only a bound one is cleared when dropped. |
| `src/vmx/vcpu.rs`, `src/svm/vcpu.rs`, `src/types.rs`, `src/pending_event.rs` | Guest addresses wrap instead of overflowing, an instruction has at most 15 bytes, running out of memory is an error, and so is an exit or access that cannot be handled (DOS-245). |
| `src/pending_event.rs` | An exception goes before the interrupts that wait, so a blocked one cannot make the queue grow (DOS-253). |
| `src/lib.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs`, `src/svm/vmcb.rs` | #DB and #AC in the guest always leave it, since their delivery can keep the CPU busy for ever (DOS-256). |
| `src/host.rs`, `src/cpuid.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | Tell the guest on AMD whether `VERW` clears the buffers and whether the CPU is safe from TSA (DOS-325). |
| `src/runtime.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | `fault_context`: where the guest was when it reached outside its memory (DOS-259). |
| `src/svm/vcpu.rs` | Keep the interrupt shadow in QEMU without KVM, whose VMRUN forgets it (DOS-309). |
| `src/svm/vcpu.rs` | In QEMU without KVM, interrupts go to the guest as virtual ones, for one that VMRUN is given can come twice (DOS-330). |
| `src/vmx/vcpu.rs` | Load the host's GDT register again after every VM exit, and clear the host's data segment selectors (DOS-297). |
| `src/host.rs`, `src/vmx/vcpu.rs` | On Intel, an NMI leaves the guest and goes to the host's handler, as on AMD (DOS-257). |
| `src/host.rs`, `src/vmx/vcpu.rs`, `src/svm/vcpu.rs` | Require a host protection check after VM exit and before restoring interrupts or dispatching the exit (DOS-054). |

## GUI component research spike

The standalone `gui/research/components` crate measures these dependencies.
Its lockfile records archive SHA-256 checksums and the full dependency graph.

| Component | Version | License used or evaluated | Spike role |
| --- | --- | --- | --- |
| [tiny-skia](https://crates.io/crates/tiny-skia/0.11.4) and tiny-skia-path | 0.11.4 | BSD-3-Clause | CPU rasterization |
| [Cosmic Text](https://crates.io/crates/cosmic-text/0.19.0) and [Swash](https://crates.io/crates/swash/0.2.9) | 0.19.0, 0.2.9 | MIT OR Apache-2.0 | Text shaping and glyph rendering |
| [Taffy](https://crates.io/crates/taffy/0.9.2) | 0.9.2 | MIT | Flex layout |
| [AccessKit](https://crates.io/crates/accesskit/0.21.1) | 0.21.1 | MIT OR Apache-2.0, with [Chromium BSD terms](https://github.com/AccessKit/accesskit/blob/0b6901a8c8e6fb1cb5a2dc7c19dc7bee1cc5ad09/LICENSE.chromium) | Core accessibility tree schema |

The text experiment selects Apache-2.0 for `self_cell` 1.3.0, which also
offers GPL-2.0-only as a separate license option. The host build dependency
`unicode-ident` 1.0.27 declares `(MIT OR Apache-2.0) AND Unicode-3.0`.
[Unicode-3.0](https://opensource.org/license/unicode-license-v3) is an
OSI-approved, MIT-like permissive license for Unicode data and software.
It is allowed in the repository and spike policies. No GPL, LGPL, or MPL
license is needed for the measured build.

The text fixture loads external Noto Sans, Noto Sans Arabic and Noto Color
Emoji fonts under SIL OFL 1.1. The checked-in golden is a rendered image.
Font files are supplied locally for reproduction. See the
[component report](docs/research/gui-components.md) for exact fixture hashes.

The compositor's Bidi_Control ranges are derived from Unicode 17.0.0
[PropList.txt](https://www.unicode.org/Public/17.0.0/ucd/PropList.txt)
under Unicode-3.0.

### Bundled wallpaper decoder dependencies

The isolated image decoder uses these crates to decode bundled PNG files at
session startup. They do not link into the compositor or kernel.
Versions and SHA-256 checksums are locked in `user/Cargo.lock`.

| Crate | Version | License |
| --- | --- | --- |
| zune-png | 0.5.3 | MIT OR Apache-2.0 OR Zlib |
| zune-core | 0.5.5 | MIT OR Apache-2.0 OR Zlib |
| zune-inflate | 0.2.55 | MIT OR Apache-2.0 OR Zlib |
| simd-adler32 | 0.3.10 | MIT |

## Pictures' decoders

The app `picture-viewer` decodes PNG and JPEG files with these crates, in its own process. Versions and
SHA-256 checksums are locked in `apps/Cargo.lock`.

| Crate | Version | License |
| --- | --- | --- |
| zune-jpeg | 0.5.19 | MIT OR Apache-2.0 OR Zlib |
| zune-png | 0.5.3 | MIT OR Apache-2.0 OR Zlib |
| zune-core | 0.5.6 | MIT OR Apache-2.0 OR Zlib |
| zune-inflate | 0.2.56 | MIT OR Apache-2.0 OR Zlib |
| simd-adler32 | 0.3.10 | MIT |

## The sound files' decoder

`user/toren-audio`, which the app `music-player` uses, decodes MP3 with this crate, a port of
[minimp3](https://github.com/lieff/minimp3) (CC0-1.0) to safe Rust. Its version and SHA-256 checksum are locked in
`user/Cargo.lock` and `apps/Cargo.lock`.

| Crate | Version | License |
| --- | --- | --- |
| nanomp3-core | 0.2.0 | MIT OR Apache-2.0 |

## Lucide dock icons

The thirteen SVGs under `assets/dock` and their raster derivatives come from
[lucide-static 0.468.0](https://www.npmjs.com/package/lucide-static/v/0.468.0).
They are terminal, calculator, grid-3x3, club, orbit, folder, app-window, cloud-sun, activity, scroll-text, package, music and hard-drive.

ISC License

Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of Feather (MIT). All other copyright (c) for Lucide are held by Lucide Contributors 2022.

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

Feather portions of Lucide

The MIT License (MIT)

Copyright (c) 2013-2023 Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## IANA time zone database

`user/toren-time/src/tables.rs` is made by `tools/timezones.py` from version 2026f of the
[time zone database](https://www.iana.org/time-zones), which is in the public domain, as packaged in
[tzdata 2026.6](https://pypi.org/project/tzdata/2026.6/) on PyPI. Nothing of the package itself is included.
`apps/settings/src/places.txt`, made by `tools/places.py`, has the zones and their countries from the same source.

## GeoNames

The towns in `user/toren-weather/src/towns.txt`, made by `tools/towns.py`, come from [GeoNames](https://www.geonames.org/),
under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), as packaged in
[geonamescache 3.0.2](https://pypi.org/project/geonamescache/3.0.2/) on PyPI and, for the names of regions,
[cities.json 1.1.67](https://www.npmjs.com/package/cities.json/v/1.1.67) on npm. Changed: a selection of the towns, their
positions rounded to a tenth of a degree, and some names replaced with the town's own. Nothing else of the packages is included.

## Unicode CLDR

The names of cities and countries in `apps/settings/src/places.txt`, and of the countries in `user/toren-weather/src/towns.txt`, come from the
[Unicode Common Locale Data Repository](https://cldr.unicode.org/), as packaged in
[Babel 2.19.0](https://pypi.org/project/babel/2.19.0/) on PyPI. Nothing of Babel itself is included. The data is under
Unicode-3.0:

Copyright © 1991-2026 Unicode, Inc.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.

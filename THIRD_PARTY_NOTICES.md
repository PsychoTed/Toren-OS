# Third-party code and licenses

utan att ändra på något, kan du göra en rak översättning till engelska.. tolka inte ord/benämningar annorlunda.

Lämna gärna översättningen som en nerladdningsbar fil OS is licensed under MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE). The following
third-party components are used:

|Component|Version|License|How it is used|
|-|-|-|-|
|[Limine](https://github.com/limine-bootloader/limine)|11.x (branch `v11.x-binary`)|BSD-2-Clause|Bootloader. Fetched during build to `vendor/limine` and placed in the ISO file|
|[noto-sans-mono-bitmap](https://crates.io/crates/noto-sans-mono-bitmap)|0.4.0|The crate: MIT OR Apache-2.0. The font Noto Sans Mono: SIL Open Font License 1.1|Console font, baked into the kernel|
|[linked\_list\_allocator](https://crates.io/crates/linked_list_allocator)|0.10.6|Apache-2.0 OR MIT|Heap allocator in the kernel|
|[sha2](https://crates.io/crates/sha2) (RustCrypto) with `digest`, `block-buffer`, `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cfg-if`|0.11.3|MIT OR Apache-2.0|SHA-384 checksums in the DFS library (`dfs/`)|

Used only during development and not shipped: QEMU (GPL-2.0), OVMF/EDK II (BSD-2-Clause-Patent),
xorriso (GPL-3.0), the Rust toolchain (MIT OR Apache-2.0), proptest (MIT OR Apache-2.0, tests in `dfs/`).

The list is updated when dependencies change (`cargo tree` and `Cargo.lock` are the source of truth). Full
license texts for Limine and Noto Sans Mono must accompany the ISO file (open item for v0.3).


## x86_vcpu (valfritt prototypberoende)

Version 0.7.1, Apache-2.0. Källa: https://crates.io/crates/x86_vcpu/0.7.1.
Upstream-commit: `d64451917eb513f3737f7366637cd1e8504b0f84`.
SHA-256 för det publicerade arkivet: `afb2c147b67bf5ad46522480d38b45d84977b47b835a692e8635801d9c7e94e3`.
Licenstexten finns i `kernel/third_party/x86_vcpu/LICENSE`. Manifestet väljer
`x86_64` utan dess standardfunktioner och aktiverar `instructions`.

Prototypgrenen har också en lokal VMX-rättning. Den lämnar EPT:s
accessed/dirty-bitar avstängda, väljer en INVEPT-variant som processorn
stöder och läser instruktionens felstatus direkt.

På integrationsgrenen spärrar VMX även utökat registertillstånd för
testgäster. CPUID döljer funktionerna, VMCS fångar skrivningar som skulle
aktivera OSXSAVE, och XSETBV godtas inte. Spärren gäller Intel-prototypen.

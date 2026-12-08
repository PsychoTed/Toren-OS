# Tredjepartskod och licenser

Disruption OS är licensierat under MIT OR Apache-2.0 (se LICENSE-MIT och LICENSE-APACHE). Följande
tredjepartskomponenter används:

| Komponent | Version | Licens | Hur den används |
|---|---|---|---|
| [Limine](https://github.com/limine-bootloader/limine) | 11.x (gren `v11.x-binary`) | BSD-2-Clause | Bootladdare. Hämtas vid bygget till `vendor/limine` och läggs i ISO-filen |
| [noto-sans-mono-bitmap](https://crates.io/crates/noto-sans-mono-bitmap) | 0.4.0 | Craten: MIT OR Apache-2.0. Typsnittet Noto Sans Mono: SIL Open Font License 1.1 | Konsoltypsnitt, inbakat i kärnan |
| [linked_list_allocator](https://crates.io/crates/linked_list_allocator) | 0.10.6 | Apache-2.0 OR MIT | Heap-allokator i kärnan |

Används bara vid utveckling och skickas inte med: QEMU (GPL-2.0), OVMF/EDK II (BSD-2-Clause-Patent),
xorriso (GPL-3.0), Rust-verktygskedjan (MIT OR Apache-2.0).

Listan uppdateras när beroenden ändras (`cargo tree` och `Cargo.lock` är facit). Fullständiga
licenstexter för Limine och Noto Sans Mono ska följa med i ISO-filen (öppen punkt till v0.3).

# ADR-0008: Licens: MIT OR Apache-2.0

- **Status:** Beslutad
- **Typ:** Grundprincip
- **Datum:** 2026-12-08

## Sammanhang

Licensen avgör vilken kod vi får låna och vad andra får göra med vår.

## Beslut

Dubbellicens MIT OR Apache-2.0, som Rust. Bidrag licensieras på samma sätt. SPDX-rad `// SPDX-License-Identifier: MIT OR Apache-2.0` i källfiler och `license = "MIT OR Apache-2.0"` i Cargo.toml.

## Alternativ som övervägdes

GPL-2.0/3.0 (kräver att ändringar delas och skulle öppna för btrfs- och Linux-kod, men andra kan då inte använda vår kod i projekt som inte är GPL), MPL-2.0.

## Konsekvenser och accepterade nackdelar

GPL-kod (btrfs, bcachefs, Linux-drivrutiner) får inte kopieras in, bara studeras. Ett företag kan ta koden, ändra den, sälja den och aldrig dela tillbaka. Det är ett medvetet val: sharing is caring.

Friheten är omfattande men inte villkorslös: både MIT och Apache-2.0 kräver att licenstexten och upphovsrättsnotiserna följer med vid vidaredistribution, och Apache-2.0 kräver dessutom att ändrade filer märks och att en eventuell NOTICE-fil följer med. Därför ska ISO-filen och binära utgåvor innehålla LICENSE-MIT, LICENSE-APACHE och THIRD_PARTY_NOTICES.md.

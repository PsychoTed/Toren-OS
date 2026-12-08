# ADR-0001: Rust (stabil, no_std) som språk för kärnan

- **Status:** Beslutad
- **Typ:** Teknikval
- **Datum:** 2026-12-08 (v0.1)

## Sammanhang

Kärnan måste skrivas i ett språk utan körtidsmiljö. Minnesfel är den största klassen av säkerhetsbuggar i C/C++-system.

## Beslut

Rust, stabil kanal (ingen nightly), `no_std`. Egen implementation av Limine-protokollet eftersom `limine`-craten kräver nightly.

## Alternativ som övervägdes

C (beprövat men minnesosäkert), C++ (samma), Zig (yngre, mindre ekosystem), Rust nightly (instabilt).

## Konsekvenser och accepterade nackdelar

`unsafe` behövs ändå i kärnan och måste granskas (K5). Vissa crates går inte att använda utan nightly. Rust är ett försprång, inte ett bevis.

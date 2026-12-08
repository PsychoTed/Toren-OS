# ADR-0005: Limine som bootladdare (tills vidare)

- **Status:** Beslutad
- **Typ:** Implementation
- **Datum:** 2026-12-08 (v0.1)

## Sammanhang

Kärnan behöver starta från både BIOS och UEFI utan att vi skriver en egen bootladdare först.

## Beslut

Limine 11 (gren v11.x-binary), BSD-2-Clause, med KASLR och hashverifiering av kärnan.

## Alternativ som övervägdes

GRUB (GPL, stort), egen UEFI-laddare (mer arbete nu), bootloader-craten (bara x86).

## Konsekvenser och accepterade nackdelar

Limine verifierar hash, inte signaturer. För verifierad boot (v0.9) måste Limine signeras med ägarens nyckel, eller ersättas av en egen minimal laddare (öppen fråga i BOOT.md).

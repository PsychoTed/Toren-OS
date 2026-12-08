# ADR-0009: Kvantsäker kryptografi och krypto-agilitet

- **Status:** Beslutad
- **Typ:** Algoritmval
- **Datum:** 2026-12-08 (rev. 3)

## Sammanhang

NIST fasar ut RSA/ECC 2030–2035. NSA (2 dec 2026) varnar för okända svagheter i vissa system i bruk. De nya gitteralgoritmerna är unga.

## Beslut

Signaturer överallt: SLH-DSA-SHA2-256s + ML-DSA-87 (båda måste stämma). Nyckelutväxling: ML-KEM-1024 + X25519. Disk: AES-256 AEAD. SHA-384/512. Krypto-agilitet är krav. CNSA 2.0 är referens, inte dogm. Se CRYPTO.md.

## Alternativ som övervägdes

LMS för boot (rev. 2; CNSA-godkänt men tillståndsbaserat, för stor driftsrisk utan HSM), bara ML-DSA (en familj), bara klassisk krypto.

## Konsekvenser och accepterade nackdelar

Stora signaturer (cirka 34 KB). Avvikelse från CNSA 2.0 (SLH-DSA är inte godkänd där). Långsam signering, vilket inte spelar någon roll för sällsynta signaturer.

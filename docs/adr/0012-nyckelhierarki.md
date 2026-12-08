# ADR-0012: En gemensam nyckelhierarki

- **Status:** Beslutad
- **Typ:** Säkerhetspolicy
- **Datum:** 2026-12-08

## Sammanhang

DESIGN.md och ARCHITECTURE.md beskrev två olika konstruktioner (nyckel härledd ur lösenord + återställningsnyckel, respektive inpackad huvudnyckel).

## Beslut

Slumpad huvudnyckel, inpackad var för sig av Argon2id(lösenord) och HKDF(återställningsnyckel), valfritt TPM + PIN. Huvudnyckeln packar in slumpade volymnycklar med generationer. Se CRYPTO.md.

## Alternativ som övervägdes

Nyckel härledd direkt ur lösenordet (byte av lösenord kräver omkryptering).

## Konsekvenser och accepterade nackdelar

Nyckelpaketen måste skyddas och dokumenteras öppet. Förlorat lösenord och förlorad återställningsnyckel = förlorad data.

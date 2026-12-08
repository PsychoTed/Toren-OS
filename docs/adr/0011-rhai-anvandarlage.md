# ADR-0011: Rhai som skriptspråk, aldrig i ring 0

- **Status:** Beslutad
- **Typ:** Teknikval
- **Datum:** 2026-12-08

## Sammanhang

Automatisering behövs, men ett skriptspråk är en stor angreppsyta och kan äta resurser.

## Beslut

Rhai (reserv: Lua), skilt från skalets kommandospråk. Kör som egna processer i användarläge med egna capabilities och gränser för tid, minne och rekursion. Fil- och nätverksåtkomst bara via uttryckliga capabilities.

## Alternativ som övervägdes

Python (för stort, svårt att sandlåda), bara skalspråk (för svagt), Rhai i kärnan (bryter princip 4).

## Konsekvenser och accepterade nackdelar

Kräver användarläge (v0.6) innan skript finns.

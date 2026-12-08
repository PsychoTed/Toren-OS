# ADR-0006: Meddelande-ID:n, strukturerade händelser och översättning i användarläge

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-08 (v0.1.1, justerad)

## Sammanhang

All text ska kunna översättas. Men en kärna som kan pluralformer och grammatik för hundratals språk strider mot liten kärna.

## Beslut

Ingen hårdkodad text. Kärnan skickar på sikt bara händelse-ID och felkoder (ABI.md). Översättning sker i användarläge, Fluent aldrig i kärnan. Minimal panik- och tidig boot-text får finnas i kärnan. Kommandon har `--json`. I dag ligger tabellen i kärnan eftersom skalet gör det. Den flyttar ut i v0.5.

## Alternativ som övervägdes

Fluent i kärnan (ursprunglig plan), bara engelska.

## Konsekvenser och accepterade nackdelar

Händelsekoder måste definieras och hållas stabila. Översättningstjänst behövs innan skalet flyttar ut.

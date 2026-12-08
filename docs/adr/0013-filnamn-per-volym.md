# ADR-0013: Filnamnspolicy per volym

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-08

## Sammanhang

Skiftlägesokänsliga filnamn passar vanliga användare men bryter Linuxprogram, Git och byggsystem.

## Beslut

Policyn (skiftläge, normalisering, Unicode-version) är en egenskap hos volymen och lagras i den. Hemvolym: bevara skiftläge, jämför okänsligt, NFC. Linuxvolym: byte-exakt. Se DFS.md.

## Alternativ som övervägdes

En global regel för hela systemet (ursprunglig plan i DESIGN.md).

## Konsekvenser och accepterade nackdelar

Program måste klara båda sorternas volymer. Uppgradering av Unicode-version kräver kollisionskontroll.

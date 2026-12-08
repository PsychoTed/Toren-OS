# ADR-0002: Egen kärna, inte Linux

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-08 (v0.1)

## Sammanhang

Målet är att pröva hur ett OS ser ut utan fyrtio års bagage. På Linux ärvs root, globala sökvägar, laddbara moduler och en monolitisk kärna.

## Beslut

Egen kärna från grunden. Linux-program stöds senare via ett kompatibilitetslager (COMPATIBILITY.md).

## Alternativ som övervägdes

Linux med hårdare sandlåda (snabbare till användbart system, men ärver arkitekturen), Redox OS som bas (bra förebild, men ett annat projekts beslut), seL4 som bas (verifierad, men C och egen byggmiljö).

## Konsekvenser och accepterade nackdelar

Enormt mycket arbete för drivrutiner och program. Inget löfte om ett komplett skrivbordssystem.

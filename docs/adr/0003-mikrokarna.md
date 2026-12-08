# ADR-0003: Mikrokärna och inga laddbara moduler i ring 0

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-08

## Sammanhang

De flesta verkliga kärnintrång och krascher (BYOVD, CrowdStrike 2024) kommer från drivrutiner och tredjepartskod i ring 0.

## Beslut

Kärnan innehåller bara minne, schemaläggning, IPC, capabilities, avbrottsroutning och tid. Drivrutiner, filsystem, nätverk och grafik kör i användarläge med MMIO-, avbrotts- och IOMMU-begränsade DMA-capabilities. **Inga laddbara moduler i ring 0, aldrig.**

## Alternativ som övervägdes

Monolitisk kärna (enklare och snabbare, men en bugg i en drivrutin äger maskinen), hybrid som Windows/macOS.

## Konsekvenser och accepterade nackdelar

Fler kontextbyten, mer komplex drivrutinsdesign, grafik blir svårast. Utan IOMMU är drivrutinsisoleringen svagare.

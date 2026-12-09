# Bidra till Disruption OS

Kul att du vill hjälpa till. Projektet är litet och experimentellt, så några regler gör stor skillnad.

## Grundregler

0. **Kod och dokumentation ändras i samma commit.** Ändrar en commit hur något fungerar
   (kommandon, minneslayout, säkerhetsskydd, format, gränssnitt) ska samma commit uppdatera
   dokumentet som beskriver det, plus en post i ändringsloggen. Posten skrivs som ett **fragment**,
   en egen fil i [`changelog.d/`](changelog.d/README.md), inte direkt under "Ej släppt" i
   `CHANGELOG.md` (så krockar inte parallella PR:er). En granskare ska kunna
   avvisa en ändring enbart för att dokumentationen inte följt med. Dokument som beskriver något
   som inte är byggt än ska säga det uttryckligen ("plan", "målbild").
1. **Läs principerna** i [docs/DESIGN.md](docs/DESIGN.md). Ett förslag som bryter mot en princip
   behöver en ADR (se [docs/adr/](docs/adr/)).
2. **Inga laddbara moduler i ring 0.** Inga undantag.
3. **Tester först:** en ändring i kärnan ska ha tester som kör i QEMU (`make test`, från 0.3).
   Säkerhetsrelevant kod ska ha ett test som försöker bryta motsvarande invariant i
   [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md).
4. **`unsafe`** bara i moduler som är listade i `docs/UNSAFE.md` (listan skapas i v0.3), och
   varje block med en `// SAFETY:`-kommentar.
5. **Inga nya beroenden** utan motivering. Inga GPL-beroenden (licensen är MIT OR Apache-2.0).
6. **Ingen hårdkodad text** i användargränssnittet. Allt via meddelande-ID (se DESIGN.md, i18n).
   Nya meddelanden behöver engelsk text. Svenska och andra språk får gärna läggas till.
7. **Skriv kryptografi aldrig själv.** Använd granskade bibliotek (se [docs/CRYPTO.md](docs/CRYPTO.md)).
8. **Ärliga påståenden** i dokumentationen: varje garanti anger sina förutsättningar.

## Granskningsfynd

Fynd från granskningar numreras per kodbas, så att det syns var de hör hemma: **DOS-NNN** för
kärnan och resten av systemet, **DFS-NNN** för DFS-biblioteket (`dfs/`) och **GUI-NNN** för det
grafiska gränssnittet (verktygslåda, kompositör, visningsdrivrutin; se
[ADR-0019](docs/adr/0019-gui-i-anvandarlage.md)). Numren återanvänds aldrig.
En PR som rättar fynd anger dem i titeln eller beskrivningen och redovisar varje ID för sig.

## Språk

- Kod, identifierare, kommandonamn och systemets egna filer: engelska.
- Kodkommentarer och dokumentation i `docs/`: svenska i dag. Engelska översättningar välkomnas.

## Licens för bidrag

Om inget annat sägs uttryckligen licensieras bidrag under MIT OR Apache-2.0, utan ytterligare villkor.
Nya källfiler börjar med:

```rust
// SPDX-License-Identifier: MIT OR Apache-2.0
```

## AI-genererad kod

Välkommet, men samma krav gäller: den som skickar in koden ansvarar för att den är förstådd, testad och
granskad. Att koden är genererad är inget skäl att lita mer på den.

## Säkerhetsproblem

Rapporteras privat, se [SECURITY.md](SECURITY.md).

# Testning och verifiering

Testning är en egen del av arkitekturen, inte något som läggs till senare. AI gör det billigt att
skriva kod, men inte att lita på den. Att generera 100 000 rader kärnkod är en sak, att kunna lita på
dem en annan, särskilt när säkerhet är projektets huvudsyfte.

Regel: en milstolpe i [ROADMAP.md](ROADMAP.md) är klar när dess tester finns och går igenom.

## Läget i v0.2

- `selftest` i skalet testar minne, heap, JIT, W^X (virtuell och fysisk) och timer.
- `crash wx|nx|null|stack|ud` visar att skydden stoppar fel.
- `make check-arm` kontrollerar att aarch64 kompilerar.
- **Saknas:** allt detta körs för hand. Inget körs automatiskt.

## Automatiska QEMU-tester (v0.3, högsta prioritet)

- `make test` startar QEMU utan grafik med en testkärna (eller bootrad `test=1`), kör `selftest` och
  avslutar QEMU med utfallet via enheten `isa-debug-exit`. Seriell utdata sparas som logg.
- Körs för **både BIOS och UEFI** (OVMF), och med och utan `-cpu max` (med och utan SMEP/SMAP/RDRAND).
- `crash`-testerna körs också: förväntat utfall är rätt undantag, inte omstart.
- `make check-arm` ingår.
- När projektet får ett repo körs allt i CI vid varje ändring.

## Testområden

| Område | Vad som ska verifieras | Från version |
|---|---|---|
| Boot | BIOS och UEFI startar till skalet | 0.3 |
| Minnesallokering | Inga överlappande allokeringar, allt frigjort minne går att få tillbaka, nollställning (K3) | 0.3 |
| Kärnans minnesskydd | W^X-granskning av alla sidtabeller (K1), skyddssidor, SMEP/SMAP där de finns | 0.3 |
| Minnesisolering | En process kan inte läsa en annan process minne (I6) | 0.4 |
| Systemanrop | Slumpade och felaktiga argument ger felkod, aldrig kärnkrasch (I8) | 0.4 |
| Capabilities | Otillåtna operationer nekas (I1), ingen rättighetsökning (I2, I3), återkallelse når alla ättlingar (I5) | 0.5 |
| IPC | Felaktiga meddelanden kan inte krascha kärnan eller tjänsten | 0.5 |
| Drivrutiner | En drivrutinskrasch isoleras och drivrutinen kan startas om. DMA utanför tilldelat område stoppas av IOMMU (I7) | 0.6 |
| Filsystem | Avbrutna skrivningar ger senast bekräftade tillstånd. Manipulerade block upptäcks (D1). Nonce-regeln (D2) | DFS-biblioteket |
| Återställning | `dfs-recovery` läser testavbilder från alla tidigare formatversioner (D3) | DFS-biblioteket |
| Uppdateringar | Korrupta, felsignerade och äldre versioner nekas. A/B går tillbaka efter misslyckad start | 0.9 |

**Säkerhetsmodellen testas, inte bara funktioner:** varje invariant i
[SECURITY_MODEL.md](SECURITY_MODEL.md) ska ha minst ett test som försöker bryta den.

## Fuzzing

- Alla tolkare av data utifrån: ACPI-tabeller, systemanropsargument, IPC-meddelanden, DFS-strukturer,
  uppdateringsmanifest, (senare) nätverkspaket och filformat i sökindexet.
- `cargo-fuzz` för kod som kan köras på Linux (DFS, tolkare). Systemanropsfuzzing inne i QEMU från v0.4.

## DFS: simulering av strömavbrott

DFS-biblioteket testas på Linux mot en simulerad disk som loggar varje skrivning och flush. Testet
"klipper" strömmen vid slumpade punkter (även mitt i ett block, och med omsorterade skrivningar som en
disk får göra mellan två flush), monterar och kontrollerar att resultatet är en bekräftad transaktion.
Samma idé som CrashMonkey och dm-log-writes på Linux. Miljontals slumpade operationer, fulla diskar och
korrupta block ingår.

## Unsafe-granskning (K5)

- Varje modul som innehåller `unsafe` listas i `docs/UNSAFE.md` (skapas i v0.3) med motivering.
- Alla andra moduler har `#![forbid(unsafe_code)]`.
- Varje `unsafe`-block har en `// SAFETY:`-kommentar som säger vilken förutsättning som gäller.
- Miri för de delar som går att köra på värden.

## Leveranskedja

- Få beroenden. Varje nytt beroende motiveras.
- `cargo audit` (kända sårbarheter) och `cargo vet` (granskade beroenden).
- **Reproducerbara byggen:** samma källkod ska ge bit-identisk kärnbild, så att vem som helst kan
  kontrollera att en signerad version kommer från den publicerade koden.
- Limine hämtas från en fast version med kontrollerad hash.

## Öppna frågor

- Egen testkärna eller samma kärna med testflagga? (Förslag: samma kärna, bootrad `test=1`, så att det
  som testas är det som körs.)
- Formell verifiering (TLA+ eller Lean) av capability-trädet innan v0.5?

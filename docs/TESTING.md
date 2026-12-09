# Testning och verifiering

Testning är en egen del av arkitekturen, inte något som läggs till senare. AI gör det billigt att
skriva kod, men inte att lita på den. Att generera 100 000 rader kärnkod är en sak, att kunna lita på
dem en annan, särskilt när säkerhet är projektets huvudsyfte.

Regel: en milstolpe i [ROADMAP.md](ROADMAP.md) är klar när dess tester finns och går igenom.

## Läget (0.3, under arbete)

- `selftest` i skalet testar minne, heap, JIT, W^X (virtuell och fysisk) och timer.
- `crash wx|hhdm|nx|null|stack|ud` visar att skydden stoppar fel.
- **`make test`** kör allt automatiskt i QEMU, utan grafik. Se nästa avsnitt.
- GitHub Actions kör `make test` vid varje push och pull request (`.github/workflows/test.yml`).
  Loggarna och den testade ISO:n sparas som artefakter (ISO:n i 30 dagar), så en ny version kan
  provas utan att bygga själv: Actions → körningen → Artifacts.

## Automatiska QEMU-tester (`make test`)

Samma kärna som vanligt, ingen separat testkärna: bootraden `test=<fall>` startar testläget
(`kernel/src/test.rs`) i stället för skalet. Testerna själva finns i `kernel/src/selftest.rs` och
delas med skalets `selftest`, så det som testas automatiskt är exakt det som går att köra för hand.

- Kärnan skriver maskinläsbara rader som börjar med `TEST: ` på serieporten och avslutar QEMU via
  enheten `isa-debug-exit` (port 0xF4): QEMU-kod **33 = godkänt, 35 = underkänt**. Tidsgräns, panik,
  trippelfel och omstart räknas också som underkänt. Ett okänt testfall är underkänt, inte överhoppat.
- `test=json` kör alla kommandon med `--json` och `tests/check_json.py` kräver att var och en ger
  exakt ett giltigt JSON-objekt, och att händelseloggen innehåller `BOOT_COMPLETE`.
- `test=selftest` kör alla självtester (21 st., inklusive händelseloggen, JSON-skrivarens
  escaping, kärnindex och JIT-gränser, slab-cacharna, återtagningen av bootladdarens minne, lås som släpps i annan ordning,
  ägda fysiska block, sömnens tidskontrakt, kärnstackarna och kärntrådarna).
  Stacktestet fyller alla platser, återanvänder en plats 200 gånger och simulerar ett sidfel mitt i
  en allokering (se MEMORY.md, Kärnstackar). Testet för
  trådar kräver tidsdelning: en tråd som snurrar utan att lämna CPU:n får inte stoppa testet.
- **Läckkontroll:** före och efter självtestet jämförs slab-objekt, heapens använda byte (utanför
  slab-sidorna), antal trådar och antal stackar. Minsta skillnad ger underkänt. Kontrollerat att en
  avsiktligt läckt `Box<u64>` (8 byte) fälls.
- **Händelsekontroll:** om någon händelse med allvarlighet `warning` eller högre har loggats under
  uppstart och självtest blir det underkänt. Körs för **BIOS och UEFI** (OVMF), och med `-cpu max` (alla
  skydd) och `-cpu qemu64` (utan SMEP, SMAP, UMIP och RDRAND). Raden `TEST: cpu` visar vilka skydd
  som faktiskt var på.
- `test=crash:<typ>` framkallar ett fel. Godkänt bara om undantagshanteraren fångar **exakt** det
  förväntade felet (rätt vektor eller rätt förklaring, t.ex. skrivning till skrivskyddad sida för
  `wx` och `hhdm`, skyddssida för `stack`). Alla typer på BIOS, `wx` även på UEFI. Loggen visar
  också händelsen `CPU_EXCEPTION` som undantagshanteraren lade i loggen.
- Tre fall visar att kärnan själv upptäcker programmeringsfel och stoppar (`panic::bug`) i stället
  för att fortsätta med trasigt tillstånd: `yield_locked` (trådbyte med ett lås hållet),
  `double_free` (samma sida frigjord två gånger) och `bad_order` (block frigjort med fel storlek).
  Godkänt bara om paniken gäller exakt det förväntade felet.
- `make check-arm` ingår.
- Testskriptet är `tests/run.sh`. Loggar: `build/test/<fall>.log`. `TEST_FILTER=crash make test`
  kör bara vissa fall. Fallen körs parallellt (`TEST_JOBS`).

Begränsningar: ingen KVM i testerna (TCG), en processor (`-smp 1`) tills SMP finns, och tangentbord
och skärm testas inte (bara att kärnan startar till den punkt där skalet annars tar över).

## Resursbudget

`tests/budget.txt` innehåller för varje mätvärde förra versionens värde och en gräns. Testet
underkänns om gränsen passeras. Gränsen höjs bara medvetet, i samma commit som ändringen och med
motivering i CHANGELOG.

| Mätvärde | Vad | 0.2.1 |
|---|---|---|
| `kernel_kib` | Kärnans avbild i minnet (ELF-segmenten, sidavrundade). Inte filstorleken, som innehåller felsökningsinfo | 336 KiB |
| `ram_used_kib` | Fysiskt minne som kärnan tagit från allokatorn i vila efter uppstart (heap, sidtabeller, stackar), 512 MiB RAM | 1 244 KiB |

Värdet efter självtestet loggas också (`when=after_selftest`). Där syns att heapen växer till drygt
3 MiB under testet och inte lämnar tillbaka minnet: heapen krymper aldrig i dag. Det är känt och
tas med slab-cacharna.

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

- Formell verifiering (TLA+ eller Lean) av capability-trädet innan v0.5?

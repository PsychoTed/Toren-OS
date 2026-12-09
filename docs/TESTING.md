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
- `test=parked` (fallet `parked-bios-smp20`, 20 kärnor): självtesterna plus kontroll att exakt 16
  kärnor startat, att resten parkerats, att **inget** av bootladdarens minne återtagits och att
  varningarna `SMP_STARTED` och `MEMORY_RECLAIMED` loggats (DOS-015). Tar ca 10 s och körs varje gång.
- `test=selftest` kör alla självtester (48 st., inklusive användarläge: ett program som gör
  systemanrop och kontrollerar att registren bevaras, ett som bara snurrar och måste avbrytas av
  timern i ring 3, tio program som gör fel (privilegierade instruktioner, I/O-port, `int 0x20`,
  kärnminne, skrivning till egen kod, körning på stacken, ogiltig instruktion, SSE och x87) och ska
  avslutas med exakt rätt undantag medan kärnan fortsätter, ett systemanrop på användarhalvans sista
  byte (icke-kanonisk returadress), systemanrop med giltiga och felaktiga pekare (kärnminne, omappat,
  0, överflöd, för långt, in på omappad sida, ogiltig UTF-8), `mem_map`/`mem_unmap` (W^X,
  allt-eller-inget), trådar och att `exit` avslutar alla trådar, två program per kärna samtidigt, samtidiga `thread_exit` i fyra trådar per process på flera kärnor
  (processen ska alltid få avslutsstatus; DOS-030), programavbilder och
  ingångspunkter som ska avvisas innan något allokeras (extrema storlekar, adressöverflöd, delvis,
  helt och direkt angränsande segment, stacken och skyddssidan, ingångspunkt i omappat minne, i
  NX-segment, i kärnhalvan, icke-kanonisk; DOS-027, DOS-028), att FSGSBASE är av på varje kärna
  (CR4 läst på kärnan själv, och `rdgsbase` i ring 3 ger #UD på varje kärna; DOS-029), och egna IST-stackar för
  dubbelfel, NMI och maskinkontroll på varje kärna (DOS-025); vidare JIT-blockens ägarskap och `map_phys`
  med felinjektion (DOS-016, DOS-017), `mem_map` på alla kärnor samtidigt (kvoten håller, exakt en
  vinnare för samma intervall, en misslyckad mappning tar aldrig bort en annan tråds sida; DOS-031),
  att heapen växer igen efter ett injicerat fel mitt i en tillväxt (DOS-032), och att `debug_write`
  och trådskapande ger fel i stället för att kärnan stannar när en injicerad allokering
  misslyckas (DOS-033), att `mem_map` ger `NO_MEMORY` när en sidtabell inte kan skapas (DOS-034), sidtabeller på alla kärnor samtidigt, CPU-uppgifterna, händelseloggen, JSON-skrivarens
  escaping, kärnindex och JIT-gränser, slab-cacharna, återtagningen av bootladdarens minne, lås som släpps i annan ordning,
  ägda fysiska block, sömnens tidskontrakt, kärnstackarna och kärntrådarna).
  Stacktestet fyller alla platser, återanvänder en plats 200 gånger och simulerar ett sidfel mitt i
  en allokering (se MEMORY.md, Kärnstackar). Testet för
  trådar kräver tidsdelning: en tråd som snurrar utan att lämna CPU:n får inte stoppa testet.
- **Läckkontroll:** före och efter självtestet jämförs slab-objekt, heapens använda byte (utanför
  slab-sidorna), antal trådar och antal stackar. Minsta skillnad ger underkänt. Kontrollerat att en
  avsiktligt läckt `Box<u64>` (8 byte) fälls.
- **Händelsekontroll:** om någon händelse med allvarlighet `warning` eller högre har loggats under
  uppstart och självtest blir det underkänt. Undantag: `USER_FAULT` från programmen som gör fel med
  flit, men exakt lika många som självtestet framkallat. Körs för **BIOS och UEFI** (OVMF), och med `-cpu max` (alla
  skydd) och `-cpu qemu64` (utan SMEP, SMAP, UMIP och RDRAND). Raden `TEST: cpu` visar vilka skydd
  som faktiskt var på.
- `test=crash:<typ>` framkallar ett fel. Godkänt bara om undantagshanteraren fångar **exakt** det
  förväntade felet (rätt vektor eller rätt förklaring, t.ex. skrivning till skrivskyddad sida för
  `wx` och `hhdm`, skyddssida för `stack`). Alla typer på BIOS, `wx` även på UEFI. Loggen visar
  också händelsen `CPU_EXCEPTION` som undantagshanteraren lade i loggen.
- Tre fall visar att kärnan själv upptäcker programmeringsfel och stoppar (`panic::bug`) i stället
  för att fortsätta med trasigt tillstånd: `yield_locked` (trådbyte med ett lås hållet),
  `double_free` (samma sida frigjord två gånger) och `bad_order` (block frigjort med fel storlek).
  Godkänt bara om paniken gäller exakt det förväntade felet. `switch_state` (DOS-019) gör samma sak
  för kontextbytets avbrottsläge som rörs med avbrott påslagna.
- `panic_smp` (DOS-021, BIOS med 4 kärnor och UEFI med 2): en tråd på kärna 1 tar konsolens lås och
  räknar för evigt, sedan panik på kärna 0. Godkänt bara om alla andra kärnor bekräftat att de
  stoppats av panik-NMI:t och räknaren står still efteråt. `tlb_timeout` (DOS-024): kärna 1 stänger av
  avbrotten och svarar aldrig, kärna 0 avmappar en sida. Godkänt bara om shootdownen ger upp med
  `tlb_shootdown_timeout`, masken är exakt kärna 1, och kärnan stoppas (sidan frigörs aldrig).
  Alla krasch- och panikfall skriver också `TEST: panic_stop stopped=N expected=M`.
- `smap` och `smep` (BIOS, `-cpu max`): en kärntråd i en adressrymd med en användarsida läser
  respektive anropar den. Godkänt bara om sidfelet har förklaringen `user_access` respektive
  `user_exec`.
- `test=ap_alloc_fail` (fallet `ap-alloc-fail`, 4 kärnor, DOS-023): felinjektion när första AP:ns
  IST-stack ska allokeras. Godkänt om just den kärnan parkerats, de andra startat med index utan hål,
  inget index registrerats utan kärna, och stacken lämnats tillbaka. Varje testkörning kontrollerar
  dessutom antalet kärnstackar efter uppstarten (`boot_stacks`: 3 för BSP + 2 per AP).
- `test=boot_map_fail` (fallen `boot-map-fail` och `boot-map-fail-uefi`, DOS-018): felinjektion när
  sidtabellerna byggs. Godkänt bara om uppstarten stoppas med `boot_map_failed` (område, adress och
  fel i paniken) innan CR3 byts, i stället för ett obegripligt sidfel senare.
- **Kompileringskontroller** (`tests/compile_fail.sh`, först i `make test`): kod som ska vara omöjlig
  att skriva läggs i en kopia av kärnan och måste ge exakt den förväntade felkoden i just den
  modulen. Ett första kontrollfall med tillåten användning måste kompilera. Fall: förfalska, läsa
  fälten i, kopiera eller skicka ett `JitBlock` (DOS-016); dela det mellan trådar eller skriva i det
  genom en delad referens eller medan en annan referens lever (DOS-026); läsa, återställa eller nollställa
  kontextbytets avbrottsläge utan `unsafe`, skapa eller kopiera det, eller använda de gamla säkra
  funktionerna (DOS-019); lägga till godtyckligt minne som ledigt eller återta bootladdarens minne
  utan `unsafe` (DOS-022). Tar några sekunder.
- `make check-arm` ingår.
- Testskriptet är `tests/run.sh`. Loggar: `build/test/<fall>.log` (seriekonsolen) och `build/test/<fall>.qemu.log` (QEMU:s
  återställningar och gästfel). Slutar QEMU utan testresultat (tidsgräns, trippelfel = QEMU-kod 0)
  skrivs slutet av båda direkt i utdata, så att ett fel i CI går att läsa utan artefakterna. Vid
  tidsgräns hämtar `tests/qemu_hang.py` dessutom, 30 s innan QEMU stoppas, varje kärnas register från
  QEMU:s monitor och skriver RIP och funktion (med inlinade anropare) per kärna; KASLR-förskjutningen
  kommer från raden `TEST: kaslr exception=...` som testläget skriver först (DOS-035). Fallet `ap-alloc-fail` loggar
  också varje avbrott (`-d int`) och visar undantagskedjan före ett trippelfel. `TEST_FILTER=crash make test`
  kör bara vissa fall. Fallen körs parallellt (`TEST_JOBS`). Varje självtest skriver sin tid
  (`TEST: selftest <id> pass ms=<tid>`), så att det syns vilka tester som gör ett fall långsamt.

- **Flera kärnor:** varje fall har ett antal kärnor (`-smp`). Självtester körs med 4, 2 och 1 kärna,
  `stress-bios` kör `test=stress` (trådar på alla kärnor i 3 s, delat lås, allokeringar) med 4.
  Självtestet `spawn_smp` skapar och avslutar trådar från alla kärnor samtidigt och kontrollerar att
  ingen stack frigjorts medan en kärna stod på den, `tlb_shootdown` att en annan kärna glömmer en
  gammal mappning.

Begränsningar: ingen KVM i testerna (TCG). Tangentbord och skärm testas inte (bara att kärnan
startar till den punkt där skalet annars tar över). Tider under TCG är brusiga: avbrottsfördröjningen
mäts och visas, men används inte som gräns.

## Resursbudget

`tests/budget.txt` innehåller för varje mätvärde förra versionens värde, en **mjuk** och en **hård**
gräns (beslut 2026-12-09). Över den mjuka: varning (i CI som `::warning`) och krav på motivering av
tillväxten i CHANGELOG. Över den hårda: underkänt. Den hårda höjs bara med ett medvetet
arkitekturbeslut. Utan gräns (`-`) mäts och visas värdet bara.

**Princip:** budgeten får aldrig motivera att säkerhetskontroller, minnesvalidering, korrekt
synkronisering eller nödvändig felhantering tas bort, eller att systemets prestanda offras (John,
2026-12-09: maximal hastighet är lika viktig som säkerheten). Den ska motverka onödig komplexitet, inte
nödvändig funktionalitet. En liten binär är inte automatiskt en effektiv kärna (statiska tabeller
kan flyttas till heapen utan att minnet minskar), därför mäts RAM lika noga som binären.

**Snabbhet och säkerhet före storlek (John, 2026-12-09).** Kärnan bantas aldrig på bekostnad av
snabbhet eller säkerhet för att hålla målet: ingen `opt-level = "z"` och ingen kod som blir
långsammare bara för att bli mindre. Budgeten är en snubbeltråd som tvingar fram en motivering, inte
ett mål i sig. Att gå över den mjuka gränsen är godtagbart när tillväxten är motiverad i CHANGELOG.
När den hårda gränsen nås föreslås en dokumenterad revidering av budgeten i stället för att koden
krymps. Första gången: 0.4 steg 3 nådde 256 KiB, och John beslutade mjuk 300, hård 384 KiB.

| Mätvärde | Vad | Gränser i 0.3 |
|---|---|---|
| `kernel_kib` | Kärnans avbild i minnet (ELF-segmenten, sidavrundade). Inte filstorleken, som innehåller felsökningsinfo. 0.2.1: 336 KiB | mjuk 300, hård 384 (0.3: 230/256) |
| `text_kib`, `rodata_kib`, `data_kib`, `bss_kib` | Samma per sektion: kod, konstanter, initierad data, nollställd data | mäts |
| `ram_used_kib` | Fysiskt minne som kärnan tagit från allokatorn i vila efter uppstart (heap, sidtabeller, stackar), 512 MiB RAM, en kärna. 0.2.1: 1 244 KiB | hård 1 370 |
| `heap_kib` | Heapens storlek i vila (ingår i `ram_used_kib`) | mäts |
| `ram_per_cpu_kib` | Extra RAM per kärna: (4 kärnor − 1 kärna) / 3 | mäts |
| `ram_per_thread_b` | RAM per kärntråd, med 16 sovande trådar | mäts |
| `irq_latency` | Tid från att timern löser ut till att hanteraren körs (medel, största) | bara information |

Värdet efter självtestet loggas också (`when=after_selftest`). Där syns att heapen växer till drygt
3 MiB under testet och inte lämnar tillbaka minnet: heapen krymper aldrig i dag. Det är känt och
tas med slab-cacharna.

## Mätvärdeshistorik

Budgeten säger om ett värde är för stort i dag. Historiken visar hur det har vuxit över tid, så att
långsam tillväxt syns innan den når en gräns. Den ligger i `tests/metrics.tsv`, en rad per PR eller
version, och är incheckad (CI-artefakter försvinner efter 30 dagar).

- `make test` mäter (`tests/measure.sh`, samma mätning som budgeten) och sparar i
  `build/test/metrics.txt`.
- `make metrics-add LABEL="PR #15"` lägger till mätningen som en ny rad. Det görs i varje PR som
  ändrar kärnan, i samma commit som ändringen. Kolumnen `commit` är den commit som mättes, med `+`
  om kärnan hade ändringar som checkades in i samma PR.
- `make metrics` visar utvecklingen per mått: värde, skillnad mot förra raden, en stapel och total
  förändring. `make metrics KEYS="text_kib bss_kib"` väljer mått.
- CI jämför mätningen med sista raden (`tests/metrics.py check`). Skiljer sig storleken ges en
  `::notice` som påminnelse. Det underkänner inte: en PR som bara ändrar dokument behöver ingen rad.
  RAM jämförs inte där, eftersom det varierar några KiB mellan körningar.

Raderna före 0.3 steg 6 är återskapade i efterhand: varje merge-commit byggd och testad med sina egna
tester och mätt med dagens `tests/measure.sh`. Före PR #7 fanns inga tester, så för 0.2.1 finns
bara storlekarna.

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

## DFS-biblioteket (`dfs/`)

Körs på värden, inte i QEMU: `cd dfs && cargo test`. CI-jobbet `dfs` (`.github/workflows/dfs.yml`)
kör dessutom `cargo fmt --check`, `cargo clippy -D warnings`, slumptesterna med 4 096 fall per
egenskap (`PROPTEST_CASES`) och bygger `no_std` för `x86_64-unknown-none` och `aarch64-unknown-none`.
Jobbet är fristående från kärnans `qemu`-jobb.
Granskningsfynd för DFS numreras DFS-001 och framåt (se CONTRIBUTING.md).

Formatet (`dfs/tests/format.rs`, se [DFS_FORMAT.md](DFS_FORMAT.md)):

- **Fältpositioner:** kodade byte jämförs med specifikationens tabeller, skrivna som siffror i testet.
  En låst summa över en etikett med fasta värden fäller oavsiktliga formatändringar.
- **Korruption:** varje enskild bitflipp (32 768 st.) i en etikett och i ett överblock upptäcks.
- **Reserverade fält:** varje reserverad byte som inte är noll avvisas, med rätt position.
- **Regler:** metadatapekare utan andra kopia, okända algoritmer, kryptofält satta utan kryptering,
  fel storlekar, överblock på fel plats i ringen, okända incompat-funktioner, rot från en senare
  transaktion. Kodaren vägrar skriva ett överblock som avkodaren skulle avvisa.
- **Slumpade indata** (proptest): slumpade byte och slumpade ändringar *bakom en korrekt checksumma*
  får aldrig ge panik, och allt som godtas kodas om till exakt samma byte.

**Fuzzning** (`dfs/fuzz/`, cargo-fuzz och libFuzzer, kräver nightly). Ett eget paket med egen
låsfil, så att biblioteket självt bara behöver stabil Rust. Sju mål:

- `format_roundtrip`: etikett, överblock och blockpekare. Checksumman räknas om före avkodningen.
  Allt som godtas måste koda tillbaka till exakt samma byte.
- `node_decode`: trädnodens avkodare, samma krav (kroken `tree::fuzz_node_roundtrip` finns bara
  med `--cfg fuzzing`, som cargo-fuzz sätter).
- `tree_ops`: godtyckliga operationer mot en `BTreeMap` på en liten enhet, så att utrymmet tar
  slut. Efter ett fel ger ommontering exakt senast bekräftade transaktion.
- `mount_damaged`: en riktig pool skadas (bitflippar, överskrivna och kopierade block), monteras
  och används. Monteras den måste innehållet vara en bekräftad transaktion.
- `forged_tree`: ett träd av godtyckliga noder där alla checksummor stämmer, som på en avsiktligt
  skriven disk. Nycklar i fel ordning mellan noder, delade barn, olika djup. Inget får ge panik.
- `fs_ops`: filoperationer mot en modell (se "Filer" nedan).
- `dir_ops`: katalogoperationer med godtyckliga namn och sökvägar (se "Kataloger" nedan).

Kör lokalt: `cd dfs/fuzz && cargo +nightly fuzz run <mål> -- -max_total_time=600`. CI-jobbet
`fuzz` kör först de sparade regressionsindata (`dfs/fuzz/regressions/<mål>/`) och sedan 60
sekunder per mål. Ett fynd sparas som artefakt och läggs, när det är rättat, i `regressions/`
tillsammans med ett vanligt test. Första körningen (4 minuter per mål, cirka 22 miljoner körningar)
hittade DFS-007. Proptest körs på stabil Rust i varje CI-körning.

## DFS: simulering av strömavbrott

DFS-biblioteket testas på Linux mot simulerade diskar (`dfs/src/dev/sim.rs`), som följer det
svaga diskkontraktet i `dfs/src/dev/mod.rs`: en skrivning är beständig först efter en lyckad
flush, skrivningar mellan två flush kan nå disken i vilken ordning som helst, och ett block kan
bli halvskrivet sektor för sektor (512 byte).

- **`CrashDevice`** har en skrivcache. `cut_power_after(n)` klipper strömmen vid anrop nummer
  `n` (det anropet kan ändå ha nått disken), och `crash_image` ger ett av de tillstånd disken får
  lämna efter sig: allt flushat finns kvar, varje block som skrivits sedan dess har någon av sina
  versioner, och med rivna skrivningar blandas ungefär vart fjärde sådant block sektor för sektor.
  Avbilden kan bli en ny `CrashDevice`, så att avbrott *under återhämtning* också kan testas.
  Ett kastat block (discard/TRIM) får nollor, behåller sitt gamla innehåll eller får
  pseudoslumpat skräp (`DiscardMode` Zeroes/Keep/Random). Standard är `Any`, där varje block
  får ett av de tre för sig, så att inget test kan luta sig mot nollor efter TRIM (DFS-002).
- **`FaultDevice`** ger läsfel, skrivfel och tyst korruption (bitflippar vid läsning). Ett skrivfel
  är antingen odelbart (`fail_writes`: inget i anropet skrivs) eller delvis (`fail_writes_partial`:
  blocken före det trasiga skrivs, sedan kommer `IoError::Medium`, DFS-003).
- **`CountingDevice`** räknar läsningar, skrivningar, flush och TRIM. Skrivförstärkningen anges i
  tusendelar (heltal, så att budgeten blir exakt på alla maskiner) och får en budget när det finns
  ett filsystem att mäta (DFS.md).
- Slumpen kommer från ett frö (`SimRng`, inte kryptografisk), så varje fel går att återskapa.
  Även skräpet efter discard kommer från ett frö (`set_discard_seed`). Tester som slumpar skriver
  ut fröet i felmeddelandet; proptest skriver ut sina indata (fröet ingår) vid fel.

Simulatorn testas själv mot en oberoende modell (`dfs/tests/dev.rs`): slumpade arbetslaster med
avbrott vid slumpade punkter får bara ge tillåtna block (sektor för sektor med rivna skrivningar),
och testerna kräver också att varje tillåten version och rivna block faktiskt *förekommer*. En för
snäll simulator skulle annars låta filsystemets tester gå igenom utan att bevisa något.

**Poolen** (`dfs/tests/pool.rs`, se DFS_FORMAT.md "Skapa, montera och bekräfta"):

- `power_cut_at_every_point`: arbetslasten skapar poolen och bekräftar 40 transaktioner (ringen
  slår runt). Strömmen klipps vid **varje** anrop (212 punkter), och för varje punkt monteras
  fem avbilder, tre med rivna block. Kravet: en bekräftad pool går alltid att montera, txg är den
  senast bekräftade eller den som pågick, roten pekar på data som stämmer med sin checksumma, och
  poolen går att fortsätta skriva i och montera igen.
- `power_cut_during_recovery`: nytt avbrott när poolen används efter ett avbrott.
- `power_cut_during_create_over_old_pool`: `create` över en gammal pool med *samma* UUID. Ett
  avbrott får bara ge den gamla poolen orörd, ingen pool eller den nya. Testet hittade att en
  delvis nollställd ring annars kan visa en äldre transaktion; därför nollställs etiketterna först.
- Felinjektion: ring A och etikett A oläsbara, tyst korruption i en kopia, båda etiketterna borta,
  överblock från en annan pool, skrivfel mitt i en bekräftelse (poolen vägrar sedan skriva tills
  den monterats om), okänd ro_compat-funktion (bara läsning), fel enhetsstorlek.
- En bekräftelse kostar exakt två block och två flush (mäts med `CountingDevice`).

Testerna är kontrollerade med avsiktliga fel: utan första flush i bekräftelsen, eller utan
nollställningen av etiketterna, fäller de.

**Utrymmesallokeringen** (`dfs/tests/space.rs`): slumpade allokeringar, frigöringar (även av
pekare från disken), bekräftelser och TRIM jämförs efter varje steg med en modell med ett
tillstånd per block: exakt samma lediga områden, aldrig överlappande allokeringar, frigjorda block
tillbaka exakt efter 32 bekräftade transaktioner, block i TRIM-kön aldrig allokerbara. Dessutom
dubbelfrigöring, fel ordning, ombyggnad vid montering och att allokeringar i följd ligger i följd.
Kontrollerat med avsiktliga fel (för kort fördröjning, ingen sammanslagning): testerna fäller.

**Montering, återgång och skrivrätt** (DFS-004–006, `dfs/tests/pool.rs` och `tree.rs`):
återgång räknar om monteringsläget och ger aldrig mer skrivrätt än det nyaste överblocket;
överblock med okända incompat-funktioner stoppar monteringen (nyast) eller ger skrivskydd
(äldre); två giltiga, olika överblock för samma txg väljs aldrig, i någon läsordning, och
scenariot återskapas utan handskrivna överblock (tillfälligt läsfel + skrivfel mellan ringarna);
en skrivskyddad pool får inga skrivningar alls (räknas med `CountingDevice`), inte heller från
lagning vid läsning; ett skrivfel i trädets noder gör poolen trasig så att nästa försök inte
skriver något. Kontrollerat med avsiktliga fel: att ta bort var och en av åtgärderna fäller
minst två tester (skrivrättskontrollen i `Tree::commit` och den i `Pool::device_mut` täcker
varandra; båda borta fäller).

**Återgång och pekare** (DFS-008, DFS-009, `dfs/tests/tree.rs`): tre transaktioner delar en inre
nod vars barn är trasigt, och monteringen måste gå förbi alla tre; en rotpekare med `psize` större
än ett block avvisas före läsning (gav panik); en rotpekare vars första kopia pekar in i
överblocksringen ger noll skrivningar vid montering och lämnar ringen orörd (lagningen skrev
tidigare över den). Skrubbning (DFS-010): bara reservkopian trasig hittas och lagas (Johns
variant av lagningstestet), rapporteras utan skrivning på en skrivskyddad pool, och en nod utan
hel kopia stoppar inte resten. Kontrollerat med avsiktliga fel: den gamla "redan besökt"-regeln,
en borttagen pekarkontroll och skrubbning som slutar vid första hela kopian fäller testen.
Uppföljning (DFS-011, DFS-012): samma ogiltiga rotpekare i två överblock får inte stoppa
monteringen (cacheträffen lade in blocket bland de nåbara); Johns strömavbrottstest för
skrubbning kräver att lagningen finns i det som garanterat överlever ett avbrott
(`durable_image`) när den rapporterats, och en flush som misslyckas ger fel och noll lagade.

**B-trädet** (`dfs/tests/tree.rs`):

- Slumpade inläggningar, borttagningar, uppslag, bekräftelser och ommonteringar jämförs med en
  `BTreeMap` (ommontering utan bekräftelse tappar ändringarna, som i modellen). Max 64 fall per
  körning, eftersom varje fall är en hel arbetslast.
- `many_keys_deep_tree`: över 4 000 nycklar i flera nivåer, ommontering, allt borttaget och allt
  utrymme tillbaka efter fördröjningen.
- `power_cut_at_every_point`: 45 transaktioner med TRIM påslaget, strömavbrott vid **varje**
  anrop, tre avbilder per punkt (två med rivna block). Innehållet måste vara exakt den bekräftade
  eller den pågående transaktionens, och trädet ska gå att fortsätta. Arbetslasten är så lång att
  TRIM faktiskt sker (kontrolleras).
- `repair_and_rewind`: en trasig kopia lagas vid läsning. Båda kopiorna av den nyaste roten
  trasiga: monteringen går tillbaka en transaktion, och nästa får ett högre nummer.
- `every_ring_txg_survives_trim`: efter 45 transaktioner med TRIM (discard i läget `Any`, tre
  frön) går **varje** transaktion som ringen har att montera med exakt sin modell. Fångar en för
  kort fördröjning, vilket avbrottstestet inte gör (det kräver bara senaste eller pågående
  transaktion). Kontrollerat: `DEFER_TXGS` 29 eller lägre fäller; 30 räcker i praktiken eftersom
  TRIM-kön skjuter återanvändningen en transaktion till. Vi har 32 (ringens storlek), alltså två
  transaktioners marginal.
- `write_error_during_commit_keeps_old_or_new`: skrivfel (delvis, DFS-003) på varje block i tur
  och ordning under en bekräftelse. Efter ommontering finns förra eller nya transaktionen, hel.
- `write_amplification_budget`: skrivförstärkning med 1, 10, 100 och 1 000 ändringar per
  transaktion mot en budget (uppmätt värde avrundat uppåt). Kravet att 1 000 per transaktion ger
  minst tio gånger lägre förstärkning än 1 per transaktion visar att batchningen fungerar.
  Budgeten får aldrig motivera att kopior eller checksummor tas bort. I steg 7a höjdes
  budgeten för 100 och 1 000 ändringar (108x och 25x) efter beslut, eftersom nyckeln växte från 8
  till 17 byte.

Kontrollerat med avsiktliga fel: gamla noder som aldrig frigörs (utrymmet kommer inte tillbaka,
budgeten sprängs), och TRIM direkt i stället för efter fördröjningen (avbrottstestet visar att en
tidigare transaktion förstörts). Testerna hittade också ett eget fel under arbetet: efter en
återgång fick nästa transaktion fel nummer.

Kvar: miljontals slumpade operationer, fulla diskar och korrupta block i träd, när träd och
allokering finns.

**Datavärden och nycklar** (steg 7a, `dfs/tests/data.rs`):

- `data_values_roundtrip`, `data_value_limits`: storlekar runt blockgränserna upp till 128 KiB,
  före och efter bekräftelse och ommontering; tomt och för stort avvisas.
- `leaf_layout_matches_spec`: lövets byte-positioner (nyckel, `vkind`, längd, datapekare,
  nollutfyllnad) låses mot DFS_FORMAT.md.
- `data_written_once_per_txg`: tio ändringar av samma värde i en transaktion ger en skrivning,
  räknat i block.
- `replaced_data_blocks_are_freed_and_mount_agrees`: efter varje transaktion räknar allokatorn
  som byggs vid montering exakt samma block som använda som den levande; allt utrymme kommer
  tillbaka när allt tagits bort.
- `keys_order_by_object_kind_offset`, `range_matches_model`: nyckelordning och
  intervallsökning (med gräns, över flera nivåer, hela objekt) mot en modell.
- `corrupt_data_block_is_detected_on_read_and_scrub`: ett trasigt datablock märks inte vid
  monteringen men ger fel vid läsning och räknas av skrubbningen; övriga värden går att läsa.
- `data_pointer_outside_data_region_makes_leaf_corrupt`: ett löv med giltig checksumma men en
  datapekare in i ringen räknas som trasigt; monteringen går tillbaka utan att skriva.
- `data_matches_model` (proptest): blandade värden, intervall, bekräftelser och ommonteringar.
- `power_cut_at_every_point_with_data`: strömavbrott vid varje anrop med datavärden och TRIM;
  efter montering är innehållet den bekräftade eller pågående transaktionen, och nya skrivningar
  förstör inget som används.
- `write_amplification_for_data`: värden om 128 KiB (som fildata) med 1, 8 och 64 per
  transaktion: 1,18x, 1,03x och 1,005x (december 2026), med budget.

Kontrollerat med avsiktliga fel: monteringen räknar inte datablocken som använda, ersatta
datablock frigörs inte, ingen kontroll av datapekare i lövet, intervallsökningen hoppar över
första barnet och skrubbningen hoppar över data. Varje fel fäller minst ett test.
Fuzzmålen `tree_ops` (värden i lövet och i datablock, intervall), `forged_tree` (löv med
godtyckliga datapekare) och `mount_damaged` (skadade datablock: fel tillåtet bara för
datavärden, aldrig fel innehåll) täcker detsamma.

**Filer** (steg 7b, `dfs/tests/fs.rs`):

- `files_match_model` (proptest, max 64 fall): skapa, skriva, korta av, läsa, ta bort,
  bekräfta och montera om, med alla styckstorlekar (4–128 KiB), mot en modell.
- `create_write_read_reopen`, `reads_past_end_and_partial`, `errors`: grundfall, läsning vid och
  efter slutet, gränsen 2^62 och ogiltiga styckstorlekar.
- `sparse_files_and_zero_chunks`: en skrivning vid 1 TiB lagrar ett stycke; hål läses som nollor;
  avslutande nollor lagras inte och ett stycke med bara nollor tas bort.
- `small_chunks_inline_large_in_data_blocks`, `truncate_shrink_then_grow_gives_zeros`,
  `remove_object_frees_everything` (borttagning läser inte datat och allt utrymme kommer
  tillbaka).
- `invalid_inode_and_chunk_are_errors`, `inode_layout_matches_spec`: manipulerade inoder, för
  långa stycken och en trasig huvudpost ger fel; inodens byte-positioner låses mot
  DFS_FORMAT.md.
- `power_cut_at_every_point_with_files`: strömavbrott vid varje anrop under skrivningar,
  avkortning och borttagning med TRIM.
- `write_amplification_for_files`: fil på 16 MiB, sekventiellt 1,03x; slumpade 4 KiB-skrivningar
  31x med 128 KiB-stycken och 4,8x med 4 KiB-stycken (december 2026), med budget och kravet att
  små stycken ger minst fyra gånger lägre förstärkning vid slumpade skrivningar.

Kontrollerat med avsiktliga fel: avkortning som lämnar kvar slutet av ett stycke eller tar bort
hela stycket, en snabbväg som tappar slutet av ett stycke, borttagning som lämnar datat,
huvudposten som aldrig skrivs och ingen kontroll av styckets längd. Varje fel fäller minst ett
test. Fuzzmålet `fs_ops` gör samma operationer på en liten enhet så att utrymmet tar slut.

**Kataloger** (steg 7c, `dfs/tests/dirs.rs`):

- `dirs_match_model` (proptest): skapa filer och kataloger, länka, ta bort, byta namn (även över
  befintliga namn och mellan kataloger), skriva, bekräfta och montera om, mot en modell av
  trädet. En operation som modellen säger ska misslyckas ska ge fel och inte ändra något; efter
  varje operation jämförs hela trädet, varje fils `nlink` och varje katalogs förälder.
- `root_exists_and_survives_reopen`, `mkdir_create_lookup_resolve`, `name_rules`,
  `hard_links_and_unlink`, `rmdir_rules`, `rename_rules`: grundfall och felfall, bland annat att
  en katalog inte kan flyttas in i sitt eget delträd och att ett namn för en fil med flera namn
  inte tar bort filen.
- `dirent_layout_matches_spec`, `forged_entries_are_errors`: hinkens byte-positioner låses mot
  DFS_FORMAT.md; förfalskade hinkar (fel hash, fel ordning, fel typ, objekt utan inod eller med
  `nlink` 0) ger `InvalidDirent` och ingen panik, och en föräldracykel stoppas.
  `unknown_name_policy_is_refused`: en okänd namnpolicy monteras inte. Enhetstestet `bucket_with_collisions` prövar
  hinkar med flera namn med en konstant hash.
- `power_cut_at_every_point_with_dirs`: strömavbrott vid varje anrop medan kataloger skapas,
  flyttas och tas bort, med TRIM. Efter montering är hela trädet exakt den bekräftade eller den
  pågående transaktionens; ett avbrott medan filsystemet skapas ger ett tomt filsystem eller inget.

Kontrollerat med avsiktliga fel: ingen kontroll av flytt in i eget delträd, `rmdir` och
`rename` över en katalog som inte är tom, ingen korskontroll av postens typ mot inoden, `nlink`
som inte räknas ned eller upp, en ersatt fil vars `nlink` inte räknas ned, och föräldraposten som
inte uppdateras vid flytt. Varje fel fäller minst ett test. Fuzzmålet `dir_ops` kontrollerar
efter varje operation att trädet är konsistent (varje katalog nås en gång, föräldrar och `nlink`
stämmer), att en avvisad operation inte ändrat något och att ommontering efter slut på utrymme ger
senast bekräftade transaktion.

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

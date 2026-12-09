# Ändringslogg

Formatet följer [Keep a Changelog](https://keepachangelog.com/sv/1.1.0/). Versioner följer
färdplanen i [docs/ROADMAP.md](docs/ROADMAP.md). ABI-ändringar markeras särskilt (se docs/ABI.md).

Nya poster skrivs inte här utan som fragment i [changelog.d/](changelog.d/README.md); de samlas in
under en versionsrubrik vid varje release (`tools/changelog.sh release`).

## [Ej släppt]

### DFS: fuzzning (steg 6)
- `dfs/fuzz/`: fem cargo-fuzz-mål (format, trädnod, operationer mot modell, skadade avbilder,
  manipulerade träd med giltiga checksummor). Eget paket med egen låsfil; biblioteket kräver
  fortfarande bara stabil Rust. Beskrivet i TESTING.md.
- CI-jobbet `fuzz`: sparade regressionsindata och 60 sekunder per mål (nightly fastlåst till ett
  datum, cargo-fuzz 0.13.2).
- **DFS-007 (hittat av fuzzningen):** en barnpekare med nivå 255 i en inre nod gav
  `attempt to add with overflow` i nodavkodaren (panik i debug-bygge, omslag i release). Nu
  `checked_add`, och noden räknas som trasig. Regressionstest i `tests/tree.rs` (skriver en sådan
  nod med giltiga checksummor och kräver återgång utan panik) och indata i
  `dfs/fuzz/regressions/node_decode/`.

### Diagnostik: oväntade undantag i CI
- `ap-alloc-fail` har underkänts några gånger i CI (aldrig lokalt): QEMU-kod 0 (troligen trippelfel)
  och en gång ett sidfel i kärnan på `rip=0x2` (adress 0) direkt efter start. I testläget skriver
  undantagshanteraren nu alla register, CR3, APIC-ID (via CPUID) och hanterarens egen adress (ger
  KASLR-förskjutningen) som `TEST: exception_regs`, och `tests/run.sh` visar dem för underkända fall.
  Orsaken är inte hittad än.

### Granskningsfynd DOS-030
- **DOS-030:** två trådar som gjorde `thread_exit` samtidigt kunde båda läsa "2 trådar", båda hoppa
  över avslutet och lämna processen med 0 trådar men utan status (`wait` gav aldrig svar). Nu avgör
  själva nedräkningen (compare-exchange) vem som är sist, och den sista sätter `Exited(0)` *innan*
  räknaren når 0. `finish` är först-till-kvarn, så en tidigare status (`exit` med kod, fel i
  programmet) bevaras. Alla vägar ut (`thread_exit`, `exit`, `check_killed`, `user_fault`) går genom
  samma funktion.
- **Test:** självtest `thread_exit_race` (41 självtester): 16 omgångar med upp till 8 processer, vardera
  med fyra trådar som gör `thread_exit` samtidigt efter en gemensam flagga. Med den gamla koden
  underkändes testet i 2 av 3 körningar med 4 kärnor.
- **Upptäckt på vägen (inte rättat här):** en *bunden* tråd kan svältas ut av obundna trådar som
  snurrar, eftersom schemaläggarens round robin har en gemensam markör för alla kärnor. Testet binder
  därför inte processerna. Rättas i en egen PR.

### DFS: granskningsfynd DFS-004–006
- **DFS-004:** `Pool::rewind` räknar om monteringsläget innan något ändras. Läget blir det
  striktaste av målets och det nyaste överblockets, så en återgång ger aldrig skrivrätt till en
  pool som nyare kod skrivit. Dessutom (hittat under arbetet): ett överblock med okända
  incompat-funktioner räknades som skadat, så monteringen kunde välja ett äldre och skriva över
  den nyare kodens transaktion. Nu `SlotContent::Unsupported`: nyast → ingen montering, äldre →
  bara läsning. Policyn står i DFS_FORMAT.md.
- **DFS-005:** två giltiga, olika överblock för samma txg väljs aldrig (tidigare vann det som
  lästes först). Numret räknas som sett, och `OpenReport::conflicting_txgs` rapporterar det.
- **DFS-006:** `Tree::commit` prövar skrivrätten innan något skrivs. Lagning vid läsning görs bara
  på en skrivbar pool. Ett fel efter att skrivningarna börjat gör poolen trasig. Skrivning till
  enheten går bara via `Pool::device_mut`, som kontrollerar skrivrätten; `Pool::device` är
  ersatt av `read`, `device_mut` och `device_ref`.

### DFS: CoW-B-träd (steg 5)
- `dfs::tree::Tree`: B-träd (nyckel `u64`, värde ≤ 1 024 byte) med copy-on-write, Merkle-
  checksummor och två kopior av varje nod, långt isär. Ändrade noder skrivs en gång per
  transaktion. Trädnodens format i DFS_FORMAT.md.
- Läsning lagar en trasig kopia. Montering verifierar hela det senaste trädet och går vid behov
  tillbaka till senaste hela transaktion (`Pool::rewind`); nästa transaktion får alltid ett högre
  nummer än alla som setts (`Pool::next_txg`).
- Allokatorn bygger upp sig vid montering från alla träd i ringen, och TRIM sker efter
  fördröjningen.
- Skrivförstärkning uppmätt och med budget i testerna (DFS.md): 455x med en ändring per
  transaktion, 22x med 1 000. Ärligt dåligt för små slumpade poster; därför batchning och senare
  avsiktslogg.
- Tester (`dfs/tests/tree.rs`, 8 st.): modell, djupt träd, strömavbrott vid varje anrop med TRIM,
  lagning och återgång, varje transaktion i ringen monterbar efter TRIM (med alla discard-lägen,
  DFS-002), skrivfel mitt i bekräftelsen (DFS-003), skrivförstärkning.

### Granskningsfynd DOS-026–029
- **DOS-026:** `JitBlock::write` tar `&mut self`. Överlappande samtidiga skrivningar gick redan inte
  att nå från säker kod (blocket är `!Sync`), men skyddet vilar nu på lånereglerna i stället för på en
  markör. Kontraktet för samtidig skrivning och körning står i MEMORY.md. Tre nya
  kompileringskontroller (`jit_sync`, `jit_write_shared`, `jit_write_aliased`).
- **DOS-027:** `process::check_image` kontrollerar hela avbilden innan något allokeras: kontrollerad
  `pages * PAGE_SIZE` och `vaddr + storlek`, hela segmentet i användarhalvan, inga överlapp mellan
  segment eller med stacken *och dess skyddssida* (annars kunde ett segment direkt under stacken ta
  bort skyddet), högst 16 segment och `MAX_PAGES_PER_PROCESS` sidor totalt (gränsen gällde tidigare
  bara `mem_map`), och W+X avvisas redan här. Nya fel: `BadRange`, `Overlap`, `TooLarge`.
- **DOS-028:** ingångspunkten måste ligga i ett körbart segment (därmed kanonisk och i
  användarhalvan) innan processen skapas; annars `BadEntry`. Självtest `user_image` (36 fall plus
  `spawn` med felaktiga avbilder utan att minne tas eller trådar skapas).
- **DOS-029:** CR4.FSGSBASE stängs uttryckligen av på varje kärna i `user::init_cpu` och
  kontrolleras direkt (ny buggkod 11 `fsgsbase_enabled`). Självtest `fsgsbase`: biten läses på varje
  kärna av en tråd som kör där, och `rdgsbase` i ring 3 ger #UD på varje kärna.
- **`.gitattributes`:** skalskript checkas alltid ut med LF (`*.sh text eol=lf`), så att `make test`
  fungerar från en Windows-klon.
- **Tester:** 40 självtester.
- **Storlek:** kärnan 256 → 268 KiB (mjuk 300): mest de nya självtesterna (36 avbildsfall, program
  och kontroller per kärna); själva kontrollerna i `check_image` och `init_cpu` är små.
### 0.4 steg 3: ABI v0, systemanrop med pekare, minne och trådar
- **Systemanrop 3–8** (ABI 0.1, docs/ABI.md): `debug_write`, `mem_map`, `mem_unmap`,
  `thread_create`, `clock_get` (TSC, monoton över kärnor) och det nya `thread_exit`.
- **Användarpekare** kopieras via rymdens lås och HHDM (`copy_from_user`/`copy_to_user`), aldrig med
  `stac`: SMAP är på hela tiden. Felaktiga pekare ger `INVALID_ARGUMENT` (MEMORY.md).
- **`mem_map`** ger nollställt minne på fasta adresser, allt eller inget, W^X (`WX_VIOLATION`), högst
  64 MiB per process.
- **Trådar i processer:** högst 16 per process; `exit` avslutar alla trådar (de övriga vid nästa
  systemanrop eller avbrott i användarläge).
- **Tester:** 38 självtester (`user_io`, `user_mem`).
- **Storlek:** kärnan 252 → 256 KiB, exakt på den gamla hårda gränsen. **Budgeten reviderad**
  (Johns beslut): `kernel_kib` mjuk 300, hård 384 KiB (var 230/256). RAM-gränserna oförändrade.

### Rättat: två slumpvisa CI-fel
- **`sched::reap` räknade ned `REAPING` innan den städade tråden släpptes.** Höll tråden den sista
  `Arc<Process>` frigjordes adressrymden (sidor och sidtabeller) först efteråt, så `wait_threads` på
  en annan kärna kunde mäta minnet för tidigt: självtestet `user_smp` underkändes ibland (sågs i
  `ap-alloc-fail`). Tråden släpps nu innan räknaren går ned. Bekräftat genom att förlänga fönstret:
  med den gamla ordningen underkänns `user_smp`, `user_mode`, `user_mem` och `address_space_smp`
  varje gång, med den nya inga.
- **Självtestet `shootdown_stall` krävde att mindre än 5 ms förflöt mellan två rader.** I QEMU kan
  den virtuella kärnan stå still längre än så när värden är belastad, så testet underkändes ibland
  (sågs i `selftest-bios-qemu64` lokalt). `Stall` provas nu med en påhittad klocka (exakt vid
  gränsen och ett steg före, ändrad mask räknas som rörelse), och med riktig klocka bara åt det håll
  som en fördröjning inte kan göra falskt. Själva tidsgränsen för shootdown är oförändrad.
- **Diagnostik för det tredje felet** (`ap-alloc-fail` slutar ibland med QEMU-kod 0 efter 3–4 s, bara
  i CI och där bara i `pull_request`-körningar hittills; 97 lokala körningar under belastning gick
  igenom): `tests/run.sh` sparar QEMU:s `-d cpu_reset,guest_errors` och skriver slutet av
  seriekonsolen och QEMU-loggen i utdata när ett fall slutar utan testresultat. Orsaken är inte
  hittad än; ingen omkörning eller ändrad tidsgräns.

### Dokumentation: realtid och ljud (ADR-0018)
- **ADR-0018:** professionellt låglatensljud är ett långsiktigt arkitekturmål. Kärnan ska inte
  omöjliggöra det: schemaläggningsklasser med realtid som capability och takgräns, prioritetsarv,
  låst minne, högupplösta timers, affinitet, begränsad tid med avbrott avstängda, delade buffertar
  utan kopiering och latensgränser för viloläge. Latens mäts i värsta fall, jitter och missade
  deadlines.
- **Färdplanen:** realtidsprimitiv i 0.5 (klasser, prioritetsarv) och 0.6 (timers, affinitet, låst
  minne), ny 0.13 (USB) och 0.14 (ljud: ljudtjänst, USB Audio Class 2, MIDI), ASIO-brygga för Wine
  under "senare", och ett avsnitt med utredningar (GPU före 0.12, ljud före 0.14).
- ARCHITECTURE.md har ett kort realtidsavsnitt. Ingen kod.

### DFS: utrymmesallokering (steg 4)
- `dfs::space::Allocator`: sammanhängande områden, next-fit (block som skrivs tillsammans hamnar
  i följd: sekventiella skrivningar och mindre fragmentering), sammanslagning av lediga områden.
- Ingen karta över ledigt utrymme på disken: allokatorn byggs vid montering från det som går att nå
  från ringens överblock (`from_reachable`), nytt avsnitt "Ledigt utrymme" i DFS_FORMAT.md.
- **Fördröjd återanvändning:** frigjorda block återanvänds först efter 32 bekräftade transaktioner,
  så att monteringen säkert kan falla tillbaka på en äldre transaktion (kravet från steg 3).
- **TRIM:** släppta block går via en TRIM-kö och blir allokerbara först när kön hämtats.
- `Extent` kan inte kopieras eller skapas utanför allokatorn; frigöring av pekare från disken
  kontrolleras mot allokatorns tillstånd (dubbelfrigöring avvisas).
- Tester (`dfs/tests/space.rs`, 7 st.) mot en modell med ett tillstånd per block.

### DFS: granskningsfynd DFS-001–003
- **DFS-001:** blockpekarens två kopior får inte överlappa på samma enhet. Tidigare jämfördes bara
  startblocken, så 100–103 och 102–105 godtogs. Nu jämförs hela intervallen
  `[block, block + ceil(psize/4096))`, slutet räknas med kontrollerad aritmetik, och regeln är
  fryst i DFS_FORMAT.md. Testas uttömmande mot en mängdmodell (1–5 block, alla startpar i ett
  fönster): delvis, helt och angränsande (tillåtet), samt överflöd vid `u64::MAX`.
- **DFS-002:** `CrashDevice` modellerade discard bara som nollor. Nu `DiscardMode`
  (Zeroes/Keep/Random/Any, standard Any) med fröstyrt skräp. Modelltestet körs i alla lägen.
- **DFS-003:** `FaultDevice::fail_writes_partial` låter blocken före det trasiga landa innan
  `IoError::Medium`. Nytt pooltest: delvis fel på varje etikett- och ringblock under `create` över
  en gammal pool ger aldrig en blandning.

### Dokumentation: Linux-personlighet och krav på ABI:t (ADR-0017)
- **ADR-0017:** tre lager för program (minimal kärna; egna program via mlibc och eget Rust
  `std`-target; oförändrade Linuxprogram via en personlighet per process). Översättningen körs i
  programmets egen process, inte med ett IPC-hopp per anrop.
- **Tio krav:** personlighet per process, uppanrop med säkerhetskontrakt (validerad kontext, egen
  stack, nästlingstak, avbrutna anrop, köer), vänteprimitiv med vänta-på-flera, tidssida, minnesobjekt
  med kloning och delning, trådtillstånd (FS/GS via systemanrop, XSAVE, 32-bitarsplats i GDT:n), ett
  gemensamt väntanrop, behovsstyrd aktivering, mätning före snabbvägar i kärnan (med en planerad
  prestandasvit) och oförändrad säkerhetsmodell för Linuxprogram.
- **FSGSBASE förblir avstängt** tills `swapgs`-hanteringen är säker med användarstyrd GS-bas (DOS-029).
- **Licenspolicy** för kompatibilitetsarbetet och **GPU-strategin hålls öppen** till en separat
  utredning före 0.12. ABI.md och COMPATIBILITY.md hänvisar till ADR:en. Ingen kod och ingen ändring
  av färdplanen.

### DFS: poolen, transaktioner och montering (steg 3)
- `dfs::pool::Pool`: skapa, montera och bekräfta transaktioner enligt nya avsnittet "Skapa,
  montera och bekräfta" i DFS_FORMAT.md. Monteringen tål en trasig etikett, en hel trasig ring,
  skadade och främmande överblock, och rapporterar vad som var trasigt (`OpenReport`).
- Efter ett skrivfel vägrar poolen fler skrivningar tills den monterats om (`PoolError::Failed`).
- `create` nollställer etiketterna först, så att ett avbrott aldrig visar en äldre transaktion ur
  en tidigare pool på samma enhet (hittat av det nya testet).
- `BlockDevice` gäller också för `&mut T`, så att en pool kan låna en enhet.
- Tester (`dfs/tests/pool.rs`, 10 st.): strömavbrott vid varje anrop i en arbetslast med 40
  transaktioner, avbrott under återhämtning, `create` över en gammal pool, felinjektion.
- Känt krav till allokeringen: frigjorda block får inte återanvändas så länge ringen kan ge
  tillbaka en transaktion som pekar på dem (dokumenterat i `pool.rs`).

### 0.4 steg 2: användarläge (ring 3) och systemanrop
- **Program i ring 3.** `process::spawn` skapar adressrymd, kopierar programmet, mappar en stack och
  startar en tråd som hoppar till användarläge. Processen hålls av tråden i schemaläggaren, så inget
  ägt värde blir kvar på kärnstacken. (Rättat på köpet: en tråd som aldrig återvände läckte sin
  startlåda, 16 byte, eftersom lådan släpptes först efter anropet.)
- **Systemanrop med `syscall`/`sysret`** (ABI 0.1): `abi_version`, `exit`, `yield`; okänt nummer ger
  `NOT_SUPPORTED`. `SFMASK` nollställer IF, TF, DF, AC, NT, IOPL och RF. En returadress utanför
  användarhalvan avslutar processen i stället för `sysret` (CVE-2012-0217). RFLAGS rensas från IOPL,
  NT, RF och VM före återgången.
- **`swapgs` på alla vägar** in och ut ur ring 3, med `lfence` mot spekulation (CVE-2019-1125).
  Undantagsstubben avgör efter själva GS-basen, så även ett undantag i fönstret runt `swapgs` får
  rätt bas.
- **TSS per kärna med `rsp0`** (sätts av schemaläggaren före varje trådbyte) och **egna IST-stackar
  för NMI och maskinkontroll** utöver dubbelfel (DOS-025). GDT med användarsegment.
- **Fel i program stoppar inte kärnan:** undantag i ring 3 avslutar processen och loggar den nya
  händelsen `USER_FAULT` (id 10, fältnyckel `pid` = 20). Grindarna i IDT:n har DPL 0 och TSS:en ingen
  I/O-bitmapp.
- **Flyttal och SIMD avstängda i användarläge** tills tillståndet sparas per tråd (annars kunde ett
  program läsa ett annats register).
- **SMEP/SMAP** verifierade: nya förklaringar `user_access` och `user_exec` för sidfel när kärnan rör
  användarminne, och kraschfallen `smap` och `smep`.
- **Tester:** 36 självtester (fem nya: `ist_stacks`, `user_mode`, `user_preempt`, `user_faults`,
  `user_smp`), 27 QEMU-fall (`crash-smap`, `crash-smep`). Läckkontrollen väntar nu tills BSP:s
  tomgångstråd startat (dess startlåda släpps då).
- **Storlek:** kärnan 240 → 252 KiB (mjuk 230, hård 256): GDT/TSS-hantering, systemanropets in- och
  utgång, processer och testprogrammen. RAM per extra kärna 32 → 66 KiB: två nya IST-stackar à
  16 KiB (NMI och maskinkontroll), som DOS-025 kräver. Nästa steg (systemanrop med pekare) går över
  256 KiB; då föreslås en dokumenterad budgetrevidering enligt principen i TESTING.md.
- **Budgetprincipen** i TESTING.md nämner nu prestanda uttryckligen: budgeten får aldrig motivera att
  systemets hastighet offras.

### DFS: blockenheter och simulerade strömavbrott (steg 2)
- `dfs::dev`: gränssnittet `BlockDevice` med ett uttryckligt, svagt kontrakt (beständigt först
  efter flush, valfri ordning mellan flush, rivna sektorer, ospecificerat innehåll efter TRIM),
  `MemDevice` i RAM och `CountingDevice` som räknar I/O och skrivförstärkning (i tusendelar).
- `dfs::dev::sim`: `CrashDevice` (skrivcache, strömavbrott vid valt anrop, avbilder med valfri
  ordning och rivna sektorer), `FaultDevice` (läsfel, skrivfel, tysta bitflippar) och `SimRng`
  (deterministisk, bara för tester).
- Tester (`dfs/tests/dev.rs`, 11 st.): samma kontrakt för alla enheter, simulatorn mot en
  oberoende modell med slumpade arbetslaster och avbrott, och krav på att varje tillåten version och
  rivna block verkligen förekommer. TESTING.md beskriver simuleringen.

### 0.4 steg 1: adressrymder per process
- **Egen användarhalva per process** (`mm::addrspace::AddressSpace`, `arch::paging::UserTables`): egna
  sidtabeller för PML4 0–255 som äger sina sidor och tabeller och lämnar tillbaka allt när sista
  `Arc` släpps. W^X, adresser bara i `0x1_0000..USER_END`, användarsidor aldrig globala.
- **`translate` omdesignad (DOS-014-antagandet):** kärnans `translate` läser fortfarande utan lås,
  men bara kärnhalvan, vars tabeller aldrig frigörs. Användarhalvan nås bara med rymdens lås.
- **Fryst kärnhalva:** alla PML4-poster i kärnhalvan skapas vid start och ändras aldrig, så varje
  rymds kopia gäller för alltid. Ny felkod `MapError::KernelSlotMissing`. +8 KiB RAM (JIT-vyernas
  tabeller skapas direkt).
- **Schemaläggaren byter CR3** när en tråd i en annan rymd tar över (`sched::spawn_in`). Rymden
  markeras aktiv på kärnan före bytet och lämnad efter, och `Drop` stoppar kärnan
  (`address_space_active`) om någon kärna fortfarande har den laddad.
- **Tester:** självtesten `address_space` och `address_space_smp` (31 självtester med `shootdown_stall`).
- **Storlek:** kärnan 232 → 240 KiB (mjuk 230, hård 256), RAM i vila +8 KiB.

### DFS: diskformat v0 och biblioteket `dfs/` (första steget)
- Nytt fristående crate `dfs/` (`no_std` + `alloc`, `std`-läge för tester), helt utan `unsafe`
  (`#![forbid(unsafe_code)]`). Inte en del av kärnan än (integration i 0.8, ADR-0010).
- **Diskformat v0.1 (utkast, inte fryst)** specificerat byte för byte i `docs/DFS_FORMAT.md`:
  enhetens layout med två kopior i var sin ände, etikett, överblocksring (32 platser × 2),
  blockpekare på 128 byte med fält för kryptering (`key_gen`, salt, nonce, tagg), komprimering och
  två kopior. Metadata utan andra kopia avvisas redan i formatet. Saltet ligger i varje pekare
  (öppen fråga i DFS.md besvarad).
- Avkodning kontrollerar magiskt värde, checksumma (SHA-384, RustCrypto `sha2` 0.11), version,
  reserverade fält och alla regler, och kan inte få panik. Kodaren vägrar skriva ogiltiga överblock.
- Tester: fältpositioner, alla bitflippar, reserverade fält, regler och slumpade indata
  (`dfs/tests/format.rs`, 23 tester). Nytt CI-jobb `dfs` vid sidan av kärnans.
- DFS.md: nytt avsnitt om slitage på flash och fragmentering på hårddiskar (skrivförstärkning ska
  mätas med budget, TRIM, transaktionsgrupper, defragmentering bara på roterande enheter).
- Granskningsfynd för DFS numreras DFS-NNN, kärnans DOS-NNN (CONTRIBUTING.md).
- Nya beroenden (bara i `dfs/`, alla MIT OR Apache-2.0): `sha2` med `digest`, `block-buffer`,
  `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cfg-if`. Bara för tester: `proptest`.

### Rättelse: falsk tidsgräns för TLB-shootdown i CI (main röd efter #21)
- **Orsak 1, tidsgränsen räknade väntan i stället för stillastående.** En kärna som väntade på sin
  tur i shootdown-kön hade 2 s totalt. Med 16 kärnor som gör shootdowns samtidigt (självtestet
  `paging_smp`) och ett lås som inte är rättvist kunde turen dröja längre än så fast alla kärnor
  svarade, och då stoppades systemet och pekade ut kärnor som inte gjort fel. Återskapat lokalt med
  `-smp 20` på en enda värdkärna (`taskset -c 0`): fallerade varje gång. Nu börjar tidsgränsen om
  när kön går framåt (ny förfrågan) eller någon bekräftar. Felvägen är oförändrad: står det helt
  still i 2 s stoppas kärnan med `tlb_shootdown_timeout`, och `unmap` returnerar aldrig utan alla
  bekräftelser.
- **Orsak 2, TSC-mätningen kunde bli för låg.** QEMU:s PIT räknar från att värdet laddas, inte från
  grinden, och TSC lästes först efter laddningen. Fick den virtuella kärnan inte köra just där
  blev TSC-tick per ms för få, och alla tidsgränser (shootdown 2 s, panikstopp 100 ms) kortare i
  verkligheten. Det förklarar CI-körningen där inte en enda kärna hann bekräfta panik-NMI:t
  (`stopped=0`): 100 ms var i praktiken mycket kortare. Nu startas TSC och APIC-timern före PIT:en,
  så ett avbrott bara kan göra mätvärdet större, och den minsta av tre mätningar gäller.
- **Test:** självtestet `shootdown_stall` (29 självtester): ett läge som ändras ger aldrig stopp,
  ett som står still ger stopp efter tidsgränsen men inte före. `crash-tlb-timeout` visar som förut
  att en kärna som aldrig svarar stoppar systemet.

### Rättelser efter granskning av 0.3: SMP-robusthet (DOS-020, DOS-021, DOS-023, DOS-024)
- **TLB-shootdown utan flytt mellan kärnor** (DOS-020): `unmap` och `tlb_shootdown` håller avbrotten
  avstängda från borttagningen och den egna invalideringen till sista bekräftelsen. Tidigare kunde en
  tråd flyttas mellan sin egen `invlpg` och shootdownen, och då hade den första kärnan varken
  invaliderat eller fått ett IPI. `poll` läser, invaliderar och bekräftar utan avbrott. Kontroll att
  operationen slutade på samma kärna (`shootdown_migrated`).
- **Panik med flera kärnor** (DOS-021): en kärna väljs atomiskt och stoppar de andra med riktade NMI.
  Konsolens lås bryts bara om alla andra kärnor bekräftat att de stoppat; annars skrivs felet bara
  till serieporten, utan lås. Panik på en annan kärna samtidigt stoppar den tyst, panik under paniken
  skriver en rad och stannar. Händelse och testläge före konsolen, och ingen av dem väntar
  obegränsat på ett lås.
- **Misslyckad start av en kärna** (DOS-023): stackarna allokeras före `cpu::register`. Vid fel lämnas
  de tillbaka, kärnan parkeras och dess index går till nästa kärna, i stället för att alla följande
  kärnor parkerades.
- **Tidsgräns för TLB-shootdown** (DOS-024): 2 s, mätt med TSC (kalibrerad mot PIT tillsammans med
  APIC-timern), även för att få skicka. Därefter kontrollerat stopp `tlb_shootdown_timeout` med
  kärnorna som inte svarat. Aldrig fortsättning, så sidan frigörs aldrig. En kärna som stoppas räknas
  inte längre och bekräftar det som väntar.
- **Tester:** `crash-panic-smp` (BIOS och UEFI), `crash-tlb-timeout`, `ap-alloc-fail` och
  `boot_stacks`-kontrollen i varje körning (25 fall). `tests/run.sh` kraschade lokalt (`set -u`) när ett
  värde gick över den mjuka gränsen: rättat.
- **Storlek: över den mjuka gränsen.** Kärnan 220 → 232 KiB (mjuk 230, hård 256). Motivering: felvägen
  vid panik finns nu i två former (konsol och låsfri serieport), NMI-stopp, tidsgränser med TSC och tre
  nya krasch-/felinjektionsfall i samma kärna som testas. Inget av det kan tas bort utan att
  garantierna ovan försvinner. Budgeten höjs inte.

### Rättelser efter granskning av 0.3: säkra gränssnitt (DOS-016 till DOS-019, DOS-022)
- **JIT-blockens ägarskap** (DOS-016): `JitBlock` har privata fält och skapas bara av `jit::alloc`.
  Säker kod kan inte längre förfalska ett block och få `write` eller `free` att skriva i, avmappa
  eller frigöra minne som blocket inte äger. Blocket frigörs när det släpps (`Drop`), kan inte
  kopieras och är varken `Send` eller `Sync`. Frigöringen tar bort den körbara vyn först och väntar
  på TLB-shootdown innan sidan lämnas tillbaka. Åtkomst via `rw_addr`, `rx_ptr`, `len` och `write`.
- **`map_phys` returnerar `Result`** (DOS-017) och kontrollerar befintliga mappningar: samma fysiska
  sida, exakt samma cacheläge, aldrig körbart, minst de begärda rättigheterna. Hela området
  kontrolleras innan något ändras, och vid fel tas de sidor anropet hunnit mappa bort igen. ACPI
  hoppar över tabeller som inte går att mappa; LAPIC och I/O APIC stoppar med tydligt besked.
  Nya felkoder i `MapError`: `Conflict`, `InvalidRange`, `InvalidFlags`. Nytt `paging::mapping`.
- **Uppstartens sidtabeller** (DOS-018): ett fel i en obligatorisk mappning (kärnans sektioner,
  HHDM) stoppar uppstarten med `boot_map_failed`, område, adress och fel, innan CR3 byts. Bara en
  kantsida som redan pekar på samma fysiska adress räknas som tillåten överlappning. Varje sida i
  kärnans sektioner kontrolleras mot de nya tabellerna före bytet.
- **Kontextbytets avbrottsläge** (DOS-019): `sync::save`, `sync::restore` och `IrqSaved::FRESH` är
  borta. I stället `unsafe fn save_for_switch`, `restore_after_switch` och `reset_for_new_thread`
  med uttryckliga villkor, som bara schemaläggaren använder. `IrqSaved` går inte att skapa eller
  kopiera utanför `sync`. Anrop med avbrott påslagna stoppar kärnan (`switch_state_misuse`).
- **Bootladdarens minne** (DOS-022): `frame::add_free` är borttagen. Bara sidor som minneskartan
  kallar bootladdarens återvinningsbara minne märks vid start och kan återtas, en gång, via
  `unsafe fn frame::reclaim_bootloader`. Kärnan och allokatorns metadata kan aldrig hamna i de fria
  listorna. `mm::reclaim_bootloader` är också `unsafe`.
- **Tester:** nya `tests/compile_fail.sh` (16 kompileringskontroller, först i `make test`), självtesten
  `jit_ownership` och `map_phys` (med felinjektion), testfallen `crash-switch-state`, `boot-map-fail`
  och `boot-map-fail-uefi` (21 fall, 28 självtester). `reclaim` kontrollerar märkningen.
- **Storlek:** kärnan 216 → 220 KiB (kontrollerna och felvägarna), RAM i vila oförändrat.

## [0.3] – 2026-12-09

Sammanfattning: flera kärnor (SMP, upp till 16) med kärntrådar och schemaläggare, automatiska
QEMU-tester i CI (18 fall, 26 självtester), resursbudget och mätvärdeshistorik, slab-cachar,
återtagning av bootladdarens minne, händelsekoder och `--json`. Kärnan 336 → 216 KiB, RAM i vila
1 244 → 1 264 KiB. Granskningsfynden DOS-001 till DOS-015 är åtgärdade. Detaljer nedan, steg för steg.

### Dokument: hårdvaruportabilitet
- Nytt `docs/HARDWARE_PORTABILITY.md`: tolv antaganden om hårdvara som koden inte får bygga in
  (lika kärnor, lika minneskostnad, koherent DMA, fysisk adress = DMA-adress, avbrott till CPU 0,
  periodiska tick, synkron TSC, bara ACPI, bara UEFI, x86:s minnesmodell, schemaläggaren styr ström),
  med läget i dag, riktning för gränssnittet och var i färdplanen det hör hemma. Ansvarsfördelning
  mellan kärnan och drivrutinernas körtidsbibliotek, ordningen när en drivrutin kraschar (återkalla,
  tysta enheten, stäng IOMMU-domänen, sedan återanvänd; karantän utan IOMMU), och AML-tolk i
  användarläge. Länkad från ARCHITECTURE.md, README och CAPABILITIES.md. Ingen kod och ingen
  ändring av färdplanen.

### Rättelser efter granskning av PR #14 (DOS-014, DOS-015)
- **Sidtabellerna är minnessäkra med flera kärnor** (DOS-014): `table() -> &'static mut [u64; 512]`
  är borta. Posterna nås som `&[AtomicU64; 512]`, så ingen `&mut` skapas och samtidiga läsningar och
  skrivningar (även processorns egna A/D-bitar) är atomiska. `map`/`unmap` under lås, nya
  mellantabeller publiceras med `Release` efter nollställning, borttagning med `swap`. `translate`
  läser utan lås, vilket är sunt eftersom tabeller aldrig frigörs (dokumenterat som förutsättning).
  `audit` går igenom tabellerna med låset taget för en konsekvent bild, men allokerar bara utan låset:
  bufferten reserveras först och genomgången görs om om den inte räcker (ingen låsordningskonflikt
  med heapen).
- **Bootladdarens minne återtas inte när en parkerad kärna står kvar i det** (DOS-015, alternativ B):
  parkerade kärnor räknas inte längre som fria från bootladdaren, och en parkerad kärna stoppar
  återtagningen (varning i `MEMORY_RECLAIMED`). Startade AP:er räknas fria först efter egen GDT och
  IDT, inte före.
- `audit` svarar på andra kärnors TLB-shootdowns medan den går igenom tabellerna med låset taget.
  Utan det väntade varje `unmap` på hela granskningen; med 16 kärnor på en långsam CI-maskin tog
  självtestet över en minut och fick tidsgränsen.
- Nytt självtest `paging_smp`: alla kärnor mappar, läser via, slår upp och tar bort sidor i samma
  tabell samtidigt, slår upp grannens sida, och huvudtråden kör W^X-granskningen parallellt; plus
  granskning med buffert 1 som ska ge samma svar (26 tester).
- Nytt testfall `parked-bios-smp20` (20 kärnor, körs varje gång): 16 startade, 4 parkerade,
  inget bootladdarminne återtaget, de två varningarna loggade. Självtestet `reclaim` kontrollerar
  båda fallen (18 fall).
- Storlek: 212 → 216 KiB laddad (kod +2 KiB: självtestet och testfallet, granskningens omförsök;
  resten är sidavrundning).

### Kärnornas identitet och topologi förberedd (0.3, steg 7)
- `kernel/src/cpu.rs`: `CpuInfo` per kärna med internt index, hårdvaru-id (64 bitar, APIC-ID nu,
  MPIDR på AArch64), sockel, kärna, SMT-tråd, L2- och LLC-domän, NUMA-nod och kapacitet. Topologin
  är `None` (okänd) och kapaciteten 1024 tills den läses in. Skrivs en gång av BSP innan kärnan
  startas och läses sedan utan lås (Release/Acquire). Schemaläggaren är oförändrad.
- APIC-ID flyttat från `arch::smp::PerCpu` till `CpuInfo`. `cpu` visar hårdvaru-id, kapacitet och
  LLC-domän; `cpu --json` har `hw_id` (ersätter `apic_id`), `capacity` och topologifälten (`null`).
- Nytt självtest `cpu_info` (25 tester).
- ARCHITECTURE.md: princip för minnesmodellen (gemensam kod förutsätter aldrig x86 TSO, `unsafe` är
  ingen genväg), uppdelningen CpuInfo / CPU-lokalt / schemaläggning, och faserna symmetrisk SMP,
  topologi, cache-, kapacitets- och energimedveten schemaläggning. Färdplanen är oförändrad.
- Tabellen över synkroniseringsregler var avbruten av en tom rad: rättat.

### Mätvärdeshistorik (0.3, steg 6)
- `tests/metrics.tsv`: kärnans resursmått per PR eller version, incheckad så att långsam tillväxt
  syns (CI-artefakter försvinner efter 30 dagar). Återskapad i efterhand från 0.2.1 till PR #14:
  varje merge-commit byggd och testad, mätt med samma skript.
- `make metrics` visar utvecklingen per mått (värde, skillnad, stapel, total förändring),
  `make metrics-add LABEL=...` lägger till senaste mätningen. CI påminner (`::notice`) om storleken
  skiljer sig från sista raden, men underkänner inte.
- Mätningen är utbruten till `tests/measure.sh`, som både budgeten och historiken använder.

### Flera kärnor (0.3, steg 5)
- **SMP:** alla kärnor startas (högst 16) via Limine, med egen GDT/TSS, IST-stack, LAPIC-timer och
  per-CPU-data (GS-basen). Överskjutande kärnor parkeras och startas aldrig (DOS-012). Ny händelse
  `SMP_STARTED` (9), nya fältnycklar `cpus` (18) och `expected` (19). Varning om färre kärnor
  startade än som fanns.
- **Schemaläggaren delas mellan kärnor** (DOS-003): `static mut SCHED` är ersatt av ett spinnlås som
  alltid tas med lokala avbrott avstängda och hålls över trådbytet, plus per-kärna nuvarande och
  föregående tråd. En tomgångstråd per kärna. En stack frigörs bara när tråden är död, inte körs
  (`on_cpu`) och ingen kärna pekar på den (dubbelkoll med räknare som ska vara 0).
- **Bootladdarens minne återtas bara när alla AP:er lämnat det.** Hann en kärna inte före
  tidsgränsen (1 s) behålls minnet och `MEMORY_RECLAIMED` blir en varning med 0 KiB. Startväntan
  jämför med antalet startade kärnor, inte med `ONLINE` (en AP som lämnat bootladdaren men ännu inte
  räknat upp `ONLINE` fick väntan att sluta för tidigt; syntes under UEFI med `-cpu qemu64`).
  Självtestets `bad_event` visar nu fälten, så ett CI-fel går att förstå utan omkörning.
- **TLB-shootdown** via IPI när en mappning tas bort. Kärnor som snurrar på ett lås svarar ändå.
- **`sti; nop`** i stället för `sti` när låsen släpps: med `sti; ret` fick timeravbrotten nästan
  aldrig plats i QEMU och stresstestet tog 70–140 s i stället för 4 s.
- Schemaläggarens sökningar går bara över använda platser, och per-CPU-räknarna för låsen har en
  cache-rad var (ingen falsk delning).
- `JitBlock::write` returnerar `Err` i stället för panik, med kontrollerad addition (granskning av
  PR #13).
- Kommandon (från Johns förslagslista): `cpu` och `cpu --json` listar kärnorna och vad som kör,
  `ps` visar kärna, nya `irq` (`interrupts`) med avbrott per kärna och `stress [s]`, även `--json`.
  Väntar: central utdata-abstraktion (0.5, användarläge), `bench` (TCG ger inga pålitliga tider),
  `hexdump` (bara i felsökningsbygge eller med capability), `lspci`, VFS, `exec`, nätverk.
- Nya självtester `smp`, `spawn_smp` (skapa och avsluta trådar från alla kärnor samtidigt, ingen
  stack frigjord under körning), `tlb_shootdown`, fler JIT-gränser (22 tester). Nya testfall
  `stress-bios` och `selftest-bios-smp1`, varje fall har ett antal kärnor (17 fall).
- **Resursbudget (beslut av John):** kärnan mjuk gräns 230 KiB (varning, kräver motivering), hård
  256 KiB (underkänt). Principen att budgeten aldrig får motivera borttagning av säkerhetskontroller,
  validering, synkronisering eller felhantering står i TESTING.md och budget.txt. Nya mått: storlek
  per sektion, heap i vila, RAM per kärna (36 KiB), RAM per tråd (16,5 KiB), avbrottsfördröjning
  (bara information).
- **Storlek:** kärnan 196 → 212 KiB (+16 KiB sidavrundat, +14,8 KiB i sektionerna):
  kod +9,0 KiB, konstanter +1,2 KiB, relokeringar +1,1 KiB, data +2,1 KiB, bss +1,3 KiB. Uppdelning:
  SMP-start, IPI och TLB-shootdown ca 2 KiB kod; flerkärnig schemaläggare ca 0,6 KiB netto;
  skalkommandon `stress`, `irq`, `cpu` med JSON ca 3 KiB; självtester för SMP ca 2,5 KiB; per-CPU-
  tabeller 2,4 KiB (`PERCPU` 1 KiB, låsräknarna 1 KiB varav 0,9 KiB utfyllnad till en cache-rad per
  kärna, `AP_ARGS` 0,25 KiB, kärnornas trådpekare 0,3 KiB). Ingen dubblerad kod hittad. Det som går
  att välja bort är skalkommandona och testerna (ca 5,5 KiB), men de är avsiktliga verktyg.
  RAM i vila med en kärna oförändrat (1 260 KiB).

### Rättelser efter granskning av PR #12 (DOS-012, DOS-013)
- **Kärnindex utan modulo** (DOS-012): per-CPU-tillståndet för låsen indexeras med ett kontrollerat
  index (`sync::check_cpu_index`). Ett index på 16 eller mer stoppar kärnan i stället för att dela
  tillstånd med kärna 0. Kravet att SMP-starten inte startar fler kärnor står i arkitekturlagrets
  kontrakt. Självtest `cpu_index`.
- **JIT-gränser** (DOS-013): 1 till 16384 sidor per block, området begränsat till 256 GiB,
  kontrollerad aritmetik, och ett misslyckat försök lämnar tillbaka sitt adressutrymme. Självtest
  `jit_limits` (21 tester).

### Synkronisering och minne före SMP (DOS-005 till DOS-011)
- **Avbrottsskydd med nästling per CPU** (DOS-006): lås som släpps i annan ordning än de togs slår
  inte på avbrotten förrän det sista är släppt. Läget sparas per tråd vid trådbyte.
- **`Guard` är inte `Send`** (DOS-005), kontrollerat vid kompilering. Avbrottsläget ligger inte
  längre i mutexen.
- **`Mutex::peek` borttagen** (DOS-007): felhanteraren läser heapens början och stackarnas storlek
  från atomiska fält.
- **Ägda fysiska block** (DOS-008): `PhysicalBlock`, `free_block`, och `into_raw`/`free_raw` där en
  mappning äger sidan. Dubbel frigöring, fel storlek och okända adresser stoppar kärnan innan
  något ändras. JIT-minnet läckte sidor om en allokering misslyckades halvvägs: rättat.
- **Trådbyte med lås hållet stoppar kärnan** (DOS-009): `yield_now`, `sleep_ms` och `exit`.
- **`sleep_ms` sover minst den begärda tiden** (DOS-010): ett tick extra i tidsgränsen.
- **Förallokerad trådtabell** (DOS-011): 128 platser, ingen allokering med avbrott avstängda i
  schemaläggaren. `spawn` returnerar `SpawnError` (stack eller full tabell).
- Nya självtester `irq_nesting`, `frame_ownership`, `sleep_contract` (19 tester) och testfallen
  `crash:yield_locked`, `crash:double_free`, `crash:bad_order` (15 fall).
- Storlek: kärnan 192 KiB, RAM i vila 1260 KiB.

### Rättelser efter granskning av steg 4 (DOS-001, -002, -004)
- **Stackallokering utan panik** (DOS-001): `mm::stack::alloc` kontrollerar kapaciteten innan något
  ändras och returnerar `Result`. Ett halvvägs misslyckat försök rullas tillbaka. Förut kontrollerades
  gränsen efter att sidorna mappats, med `assert!`. `sched::spawn` returnerar nu också `Result`.
- **Begränsat område med återanvändning** (DOS-002): 128 platser om 256 KiB (32 MiB), frigjorda
  platser delas ut igen. Förut återanvändes adresserna aldrig. Skyddsområdet under en stack är nu
  minst 128 KiB i stället för en sida.
- **Typat ägarskap** (DOS-004): `KernelStack` går inte att kopiera och `free` tar det som värde, så
  dubbel frigöring och frigöring av en godtycklig adress inte går att skriva. `reap` frigör bara
  stackar för trådar som är döda och inte kör.
- Nytt självtest `stacks` (16 tester): full kapacitet plus ett försök till, 200 gånger skapa och
  frigöra, simulerat fel mitt i, storleksgränser, skyddsområde.
- DOS-003 (lås mellan kärnor) åtgärdas i SMP-steget, där det går att testa.

### Trådar och schemaläggare (0.3, steg 4)
- **Kärntrådar** med egna stackar (16 KiB, skyddssida) och en **schemaläggare** med round robin och
  tidsdelning via timeravbrottet (10 ms). Skalet blir tråd 0, en tomgångstråd sover med `hlt`.
  `sleep` och skalets väntan på tangenter låter andra trådar köra, och väntan räknas som tomgång.
- Nytt kommando **`ps`** (`tasklist`), även `--json`.
- **Låsen stänger av avbrott** medan de hålls, så en tråd som håller ett lås inte kan avbrytas.
  Utan det kunde schemaläggaren låsa sig.
- Stackar kan frigöras (`mm::stack::free`), och upp till 64 stackar samtidigt (förut 16, utan free).
  Ersatt av rättelserna ovan.
- Självtest för trådar (15 tester). Testläget kontrollerar också **läckor** (slab-objekt, heap,
  trådar, stackar före och efter självtestet) och att inga **varnings- eller felhändelser** loggats.
- Storlek: kärnan oförändrad (188 KiB), RAM i vila +20 KiB (tomgångstrådens stack och trådtabellen).

### Minne (0.3, steg 3)
- **Konsolens rutnät på heapen** i exakt skärmens storlek, tecken och färg packade i 4 byte. Kärnans
  avbild krymper från 364 till 188 KiB (den statiska tabellen för 240x100 tecken tog 188 KiB).
  Budgetgränsen sänks från 370 till 210 KiB.
- **Bootladdarens minne återtas** efter uppstarten (ca 2,5 MiB i QEMU med BIOS). Det kärnan behöver
  kopieras först, och läsningar av Limine-svar efter återtagningen stoppas med panik i stället för att
  läsa frigjort minne. Ny händelse `MEMORY_RECLAIMED` (8). `mem -v` visar regionerna som återtagna.
- **Slab-cachar** för allokeringar upp till 1 KiB (sju storleksklasser), ovanpå heapen. Objekt
  nollställs när de frigörs, tomma slabs lämnas tillbaka. `mem` och `mem --json` visar dem.
- Nya självtester: slab-cacharna och återtagningen (14 tester).
- Känt kvar: heapen lämnar aldrig tillbaka sidor till buddy-allokatorn (se MEMORY.md).
- CI laddar upp den testade ISO:n som artefakt vid varje push (30 dagar).

### Händelser och `--json` (0.3, steg 2)
- **Strukturerade händelser** (`event.rs`, ADR-0006): stabila händelse-ID:n och fältnycklar, listade
  i ABI.md. Sju händelser i dag, bl.a. `BOOT_COMPLETE`, `CPU_EXCEPTION`, `KERNEL_PANIC` och
  `MEMORY_ALLOCATION_FAILED`. Loggen är en statisk ringbuffert (32 händelser) som aldrig väntar på
  sitt lås, så den fungerar även i undantagshanteraren.
- Nytt kommando **`log`** (`dmesg`): beskrivning på användarens språk, ID och fält oöversatta.
- **`--json`** för 12 kommandon (`ver mem cpu date uptime locale ls pools security acpi selftest
  log`). Egen minimal JSON-skrivare utan beroenden (`json.rs`). `help` markerar kommandona med `*`.
- Nya självtester: händelseloggen och JSON-skrivarens escaping (12 tester).
- Nytt testfall `test=json`: alla `--json`-utdata tolkas och måste vara giltig JSON.
- Krasch-testerna visar också händelsen som hamnade i loggen.
- Storlek: kärnan +20 KiB (344 → 364 KiB, gräns 370). JSON-skrivaren är avsiktligt `inline(never)`
  och icke-generisk, vilket sparade 16 KiB mot första versionen.

### Tester (0.3, steg 1)
- **`make test`**: automatiska tester i QEMU utan grafik. Bootraden `test=<fall>` startar kärnans
  testläge i stället för skalet, och utfallet rapporteras via `isa-debug-exit` (33 = godkänt,
  35 = underkänt). 11 fall: självtestet på BIOS och UEFI, med `-cpu max` och `-cpu qemu64`, samt alla
  `crash`-typer, där bara exakt rätt fångat fel godkänns.
- Resursbudget i `tests/budget.txt`: kärnans storlek (0.2.1: 336 KiB) och RAM i vila (0.2.1:
  1 244 KiB) mäts och jämförs med förra versionen. Testläget kostar 8 KiB kod.
- Självtesterna och de avsiktliga felen flyttade från `shell.rs` till `selftest.rs`, som delas av
  skalet och testläget. Varje test har ett stabilt namn för loggar.
- GitHub Actions kör `make test` vid varje push och pull request.

### Dokumentation (dataskydd, 2026-12-09)
- DESIGN.md, princip 1: inga bakdörrar, ingen nyckeldeposition och ingen försvagning av skydd för att
  de kan missbrukas.
- CRYPTO.md: nyckelplatser och flyttbarhet. Återställningsnyckeln (256 bitar) är hårdvaruoberoende,
  TPM är aldrig enda vägen in. Låsning (Standard Lock, Vault Lock, Secure Logout) beskrivs som framtida
  designkoncept med krav och begränsningar, inte som garanti. Frysning och nyckelradering tar inte bort
  redan dekrypterad data ur RAM eller VRAM.
- DFS.md: DFS-metadata autentiseras symmetriskt (AEAD, MAC). Inget asymmetriskt signerat överblock
  utan konkret behov. SLH-DSA + ML-DSA gäller signerade systemartefakter. Redundant kritisk metadata
  är en grundprincip, spegling och paritet framtida tillval.
- MEMORY.md: DMA-buffertarnas ägande och livscykel inför drivrutiner i användarläge. IOMMU-mappningar
  avmappas och IOTLB töms bekräftat innan buffertar återanvänds eller exponeras.

## [0.2.1] – 2026-12-08

### Säkerhet (rättelse av 0.2)
- **Fysisk W^X.** I 0.2 var kärnkoden skrivbar via sitt HHDM-alias: alla 14 kodsidor kunde skrivas via
  den direkta mappningen av fysiskt minne, trots att kodens egen mappning var skrivskyddad. Hittat efter
  extern granskning. Kärnans avbild speglas nu bara läsbart. Se ADR-0015 (ersätter ADR-0007).
- `audit()` granskar nu även per fysisk sida (alla alias), och JIT-dubbelmappning räknas separat som
  kontrollerat undantag. `security` visar båda nivåerna.
- Nya tester i `selftest`: kärnkoden är skrivskyddad via HHDM, och granskningen upptäcker ett JIT-alias
  som försvinner när blocket frigörs (10 tester totalt). Nytt läge `crash hhdm`.
- JIT-testet frigör sitt minne (`mm::jit::free`).

### Dokumentation (konsol och resurser)
- ADR-0016: konsolens färgschema är fastställt som standard och ändras bara genom en ny ADR.
  Kommentar i `console.rs` pekar dit.
- ROADMAP 0.3: testerna mäter kärnans storlek och RAM i vila och jämför med förra versionen.

### Dokumentation (GUI)
- Nytt dokument `docs/GUI.md`: designriktning för skrivbordsmiljön (koncept, inte beslut). Länkat från
  ARCHITECTURE.md, README och ROADMAP (0.12). Avsnitt 8 kompletterat med säkerhetskrav för inmatning,
  urklipp och skärminnehåll.

### Dokumentation (2026-12-08, efter andra externa granskningen)
- ADR:er är historiska dokument: ändringar görs med nya ADR:er (fältet Ersätter / status Ersatt av).
  ADR-0001–0014 är utgångsläget. Nytt fält **Typ** (grundprincip, arkitektur, säkerhetspolicy,
  teknikval, implementation, algoritmval) i alla ADR:er (även ADR-0015) och i mallen.
- BOOT.md: installerad version, bekräftad version och lägsta säkerhetsversion är skilda begrepp, med
  exakta regler för när var och en flyttas fram, så att automatisk återgång och anti-rollback inte krockar.
- CAPABILITIES.md: capability-budget per process, gräns för trädets djup och avbrytbar återkallelse är
  krav före v0.5.
- CRYPTO.md: signerad kryptopolicy (obligatoriska kombinationer, utfasade och förbjudna algoritmer,
  verifierade övergångar, skydd mot nedgradering) som krav till v0.9.
- ADR-0008: MIT och Apache-2.0 kräver att licenstexter och upphovsrättsnotiser följer med vid distribution.
- README och ROADMAP: dokumentationen räcker för nu, fokus tillbaka på koden.

### Dokumentation (2026-12-08, efter extern granskning)
- Principer 5–7 tillagda i DESIGN.md: användaren har kontrollen, transparens som standard, fel isoleras.
- En enda färdplan, `docs/ROADMAP.md`. Ny ordning: tester och användarläge först, DFS utvecklas som
  separat bibliotek och integreras i 0.8, verifierad boot 0.9.
- Nya dokument: SECURITY_MODEL, THREAT_MODEL, CAPABILITIES, IPC, ABI, DFS, CRYPTO, BOOT, IDENTITY,
  COMPATIBILITY, TESTING, `adr/` (ADR-0001–0014), samt SECURITY, CONTRIBUTING och
  THIRD_PARTY_NOTICES i roten.
- ARCHITECTURE.md är nu en översikt med dokumentkarta. Detaljer har flyttat till egna dokument.
- Säkerhetslöften nyanserade: varje garanti anger sina förutsättningar (SECURITY_MODEL.md).
- Kryptografi: SLH-DSA + ML-DSA-87 för signaturer i stället för LMS (tillståndsbaserad signering är en
  driftsrisk). CNSA 2.0 är referens, inte dogm.
- DFS: formell nonce-regel som håller vid återställda ögonblicksbilder, kloner och återställda
  diskavbilder. AES-256-GCM-SIV utvärderas som förstahandsval. Diskformatet har alla kryptofält från
  första skrivbara versionen. `dfs-recovery` och öppet format är krav.
- En gemensam nyckelhierarki (slumpad huvudnyckel, inpackad av lösenord och återställningsnyckel).
- Filnamnspolicy per volym, med lagrad Unicode-version.
- Kärnan ska skicka strukturerade händelser, översättning (Fluent) sker i användarläge. `--json` tidigt.
- Rhai kör aldrig i ring 0 och får resursgränser.
- Ägarskap: User, Administrator, System Owner. Identitetsmodell.
- CONTRIBUTING: regeln att kod och dokumentation ändras i samma commit.
- Källkoden flyttad till ett git-repo med historik från v0.1 (taggarna v0.1, v0.1.1, v0.2).

## [0.2] – 2026-12-08
### Tillagt
- Buddy-allokator, egna sidtabeller, heap i kärnan.
- W^X i hela kärnan med granskning av alla sidtabeller, KASLR, skyddssidor, nollställning,
  SMEP/SMAP/UMIP där CPU:n har dem.
- JIT-minne via dubbelmappning.
- APIC-timer (100 Hz), tangentbord och seriell port via avbrott. Processorn sover när inget händer.
- Kommandon: `security`, `selftest`, `pools`, `acpi`, `uptime`, `sleep`, `crash wx|nx|null|stack`.
- Licensfiler: MIT OR Apache-2.0.

## [0.1.1] – 2026-12-08
### Tillagt
- Flerspråkigt gränssnitt (engelska, svenska) via meddelande-ID:n.
- Språk och tangentbordslayout som separata inställningar på bootraden.

## [0.1] – 2026-12-08
### Tillagt
- Boot via Limine (BIOS och UEFI) i QEMU x86_64, grafisk textkonsol, PS/2-tangentbord (se, us),
  seriell konsol, skal med DOS- och Linux-namn, felskärm för CPU-undantag.
- aarch64-stomme som kompilerar.

# Arkitektur: översikt

Status: målbild, reviderad 2026-12-08 (rev. 3, efter extern granskning). DESIGN.md säger *varför*,
det här säger *hur* på övergripande nivå, och detaljdokumenten nedan säger resten.

**Läget i dag (v0.3, 0.4 under arbete: adressrymder per process finns, ring 3 inte än):** kärnan har egen minneshantering med W^X, KASLR och skyddssidor, avbrott,
kärntrådar och flera kärnor (SMP), och testas automatiskt i QEMU. Men allt kör fortfarande i ring 0, det finns inga processer och inget användarläge. Skydden gör kärnan
robustare mot sina egna buggar, men **det finns ingen gräns mellan program ännu**. Allt om
capabilities, drivrutiner i användarläge, kryptering och verifierad boot nedan är plan.

## Dokumentkarta

| Dokument | Innehåll |
|---|---|
| [DESIGN.md](DESIGN.md) | Principer 1–7 och varför |
| [ROADMAP.md](ROADMAP.md) | Den enda färdplanen |
| [SECURITY_MODEL.md](SECURITY_MODEL.md) | Garantier (invarianter) systemet ska ge, och gränserna för dem |
| [THREAT_MODEL.md](THREAT_MODEL.md) | Angripare, lärdomar från verkliga angrepp, vad som är utanför vår kontroll |
| [CAPABILITIES.md](CAPABILITIES.md) | Capabilities: livscykel, delegering, återkallelse |
| [IPC.md](IPC.md) | Kommunikation mellan processer och tjänster |
| [ABI.md](ABI.md) | Gränssnittet mellan kärna och användarläge, versionering, felkoder |
| [MEMORY.md](MEMORY.md) | Minneshantering: byggt i 0.2 och målbild |
| [DFS.md](DFS.md) | Filsystemet: pooler, volymer, diskformat, nonces, återställning |
| [DFS_FORMAT.md](DFS_FORMAT.md) | DFS diskformat byte för byte (v0, utkast) |
| [CRYPTO.md](CRYPTO.md) | Algoritmer, nyckelhierarki, krypto-agilitet, kvantsäkerhet |
| [BOOT.md](BOOT.md) | Bootkedja, verifierad boot, uppdateringar, återställningsläge |
| [IDENTITY.md](IDENTITY.md) | Identiteter, ägarskap (User, Administrator, System Owner) |
| [COMPATIBILITY.md](COMPATIBILITY.md) | Linux-lager, Wine, emulatorer |
| [GUI.md](GUI.md) | Grafiskt gränssnitt och skrivbordsmiljö (koncept, inte beslut) |
| [HARDWARE_PORTABILITY.md](HARDWARE_PORTABILITY.md) | Antaganden om hårdvara som koden inte får bygga in (NUMA, DMA, IOMMU, avbrott, tid, firmware, ström) |
| [TESTING.md](TESTING.md) | Automatisk verifiering, fuzzing, unsafe-granskning |
| [adr/](adr/) | Beslut med alternativ och accepterade nackdelar |

## Lagren

```
┌──────────────────────────────────────────────────────────┐
│ Program                                                  │
│   egna program (Disruption API)  │  Linuxprogram (lager) │
├──────────────────────────────────────────────────────────┤
│ Systemtjänster i användarläge                            │
│   filsystem (DFS) · nätverk · fönster · sökindex ·       │
│   översättning (Fluent) · powerbox · uppdatering         │
├──────────────────────────────────────────────────────────┤
│ Drivrutiner i användarläge (MMIO, avbrott, DMA via IOMMU │
│ – allt som capabilities)                                 │
├──────────────────────────────────────────────────────────┤
│ Mikrokärna (ring 0): minne · schemaläggning · IPC ·      │
│ capabilities · avbrottsroutning. Inga laddbara moduler.  │
├──────────────────────────────────────────────────────────┤
│ Bootkedja: firmware → Limine → kärna (verifierad, BOOT)  │
├──────────────────────────────────────────────────────────┤
│ Hårdvara och firmware (mestadels utanför vår kontroll)   │
└──────────────────────────────────────────────────────────┘
```

## Beslut i sammandrag

| Område | Beslut | Detaljer |
|---|---|---|
| Kärnmodell | Mikrokärna. Drivrutiner, filsystem, nätverk, grafik i användarläge. **Inga laddbara moduler i ring 0** | [ADR-0003](adr/0003-mikrokarna.md) |
| Behörighet | Capabilities, inga globala sökvägar, ingen root. Kärnan håller rättigheter och återkallelse, tjänster håller rikare policy | [CAPABILITIES.md](CAPABILITIES.md) |
| ABI | Versionerat, språkneutralt, inte Rusts interna ABI | [ABI.md](ABI.md) |
| Minne | Pooler med egenskaper (även kostnad, bandbredd, DMA-adresserbarhet, synlighet per enhet), buddy + slab, W^X utan undantag i kärnan | [MEMORY.md](MEMORY.md) |
| Filsystem | Eget CoW-filsystem (DFS) som separat bibliotek, testat på Linux innan integration. Öppet format, `dfs-recovery` | [DFS.md](DFS.md) |
| Diskkryptering | AEAD per block med per-transaktion härledda nycklar. AES-256-GCM-SIV utvärderas mot AES-256-GCM | [CRYPTO.md](CRYPTO.md), [DFS.md](DFS.md) |
| Signaturer | **SLH-DSA-SHA2-256s + ML-DSA-87**, båda måste stämma, för rot, boot och uppdateringar (tillståndslöst, LMS valdes bort) | [CRYPTO.md](CRYPTO.md), [ADR-0009](adr/0009-kvantsaker-kryptografi.md) |
| Krypto-agilitet | Krav. Algoritm-ID och version i varje format | [CRYPTO.md](CRYPTO.md) |
| Systemvolym | Skrivskyddad, Merkle-verifierad, A/B med automatisk återgång | [BOOT.md](BOOT.md) |
| Ägarskap | User, Administrator, System Owner | [IDENTITY.md](IDENTITY.md) |
| Licens | MIT OR Apache-2.0 | [ADR-0008](adr/0008-licens.md) |

## Mikrokärnan i korthet

- **I kärnan:** fysiskt och virtuellt minne, adressrymder, schemaläggning, IPC, capability-tabeller,
  avbrottsroutning, tidtagning. Inget annat.
- **Kostnaden, ärligt:** fler kontextbyten och mer komplex drivrutinsdesign. seL4 och QNX visar att IPC
  kan vara snabb nog, och Redox går samma väg. Delat minne och asynkrona köer håller overheaden nere.
  Grafik är det svåraste fallet.
- **Användarläge räcker inte:** en drivrutin i ring 3 som kan programmera DMA mot godtyckligt minne är
  lika farlig som en i ring 0. Därför får en drivrutin exakt tre sorters capabilities: sina
  MMIO-register, sina avbrott, och DMA begränsad av IOMMU till sina egna buffertar. Utan IOMMU (t.ex.
  delvis på Pi 5) är skyddet svagare, och systemet ska säga det (`security`).
- **När en drivrutin kraschar** kan kärnan starta om den. Men den funktion drivrutinen gav (disk,
  nätverk, skärm) kan vara borta tills dess, och om det var diskdrivrutinen kan pågående skrivningar
  gå förlorade. Isolering begränsar skadan, den gör den inte noll.

## Trådar och schemaläggning (byggt i 0.3)

- **Kärntrådar** (`kernel/src/sched.rs`) med egen stack om 16 KiB och skyddssida. Skalet är tråd 0
  ("main"), och en tomgångstråd kör `hlt` när inget annat kan köra. `ps` (och `ps --json`) visar
  trådarna, deras tillstånd och CPU-tid.
- **Round robin med tidsdelning:** timeravbrottet (100 Hz) byter tråd, så en tråd som aldrig lämnar
  CPU:n kan inte stoppa de andra. Trådar kan också lämna CPU:n själva eller sova. Inga prioriteter
  än: de kommer med processer. Varje kärna har en egen markör och går vidare från den tråd den själv
  valde senast, så varje tråd som kärnan får köra nås inom ett varv av kärnans egna val. (Med en
  gemensam markör kunde en bunden tråd svältas ut när de andra kärnorna hela tiden flyttade
  markören; självtest `pinned_fairness`.)
- **Kontextbyte** (`arch::x86_64::context`): bara de register ABI:t kräver bevarade, plus RFLAGS,
  sparas på trådens egen stack. Ingen FPU-status, eftersom kärnan byggs utan flyttal.
- **Lås stänger av avbrott** medan de hålls (`sync::Mutex`). En tråd som håller ett lås kan alltså
  inte avbrytas, och ingen annan tråd kan snurra för evigt på ett lås vars ägare aldrig får köra.
  Se Synkronisering nedan. Stackar för döda trådar frigörs utanför schemaläggningen, med avbrott påslagna, och bara för
  trådar som inte kör. Tråden äger sin stack (`KernelStack`, se MEMORY.md) och ägarskapet lämnas
  till `mm::stack::free` när den städas bort. `spawn` returnerar fel i stället för panik när det inte
  finns plats för fler stackar.
- **Trådtabellen är förallokerad** (128 platser, en gång vid start), så schemaläggaren allokerar
  aldrig med avbrott avstängda. `spawn` ger `TooManyThreads` när den är full.
- **`sleep_ms(ms)` sover minst `ms`**, med 10 ms upplösning: tidsgränsen räknas med ett tick extra
  eftersom anropet kan komma var som helst i ett tick-intervall. Högst `ms` + 10 ms plus tiden tills
  tråden får köra.
- **Flera kärnor (SMP, 0.3 steg 5).** Kärnorna startas via Limines MP-förfrågan innan
  bootladdarens minne återtas. Varje kärna får egen GDT/TSS, IST-stackar (dubbelfel, NMI, maskinkontroll), LAPIC-timer, startstack (som
  blir dess tomgångstråd) och per-CPU-data via GS-basen. Högst 16 kärnor (`sync::MAX_CPUS`):
  överskjutande kärnor, eller kärnor som inte får stackar, parkeras med avbrott avstängda och
  startas aldrig (DOS-012). Händelsen `SMP_STARTED` säger hur många som startade av hur många som
  fanns. En kärna räknas som fri från bootladdaren först när den har egen stack, egna sidtabeller,
  egen GDT och egen IDT. En parkerad kärna står kvar på Limines stack, GDT och IDT (ett NMI kan
  använda dem trots `cli`), så **när någon kärna parkerats återtas inget av bootladdarens minne**
  (DOS-015, alternativ B). Detsamma gäller om inte alla AP:er hunnit lämna det inom 1 s. Båda ger
  varning i `MEMORY_RECLAIMED`: hellre 1–2 MiB kvar i reserv än en kärna som kör i minne som delats
  ut igen. Att ge parkerade kärnor egen stack och egna tabeller (alternativ A) kan göras senare.
- **En gemensam kö, ett lås.** Schemaläggarens data (trådtabellen och varje kärnas nuvarande och
  föregående tråd) skyddas av ett spinnlås som alltid tas med lokala avbrott avstängda (DOS-003).
  Låset hålls *över* trådbytet och släpps av tråden som tar över, och den gamla tråden är markerad
  `on_cpu` tills dess, så ingen annan kärna kan välja den eller frigöra dess stack innan registren är
  sparade. `reap` dubbelkollar mot alla kärnors nuvarande och föregående tråd. Per-CPU-köer kommer
  när ett lås blir en flaskhals.
- **Realtid (mål, [ADR-0018](adr/0018-realtid-och-ljud.md)):** schemaläggaren saknar prioriteter i
  dag, men ska få klasser (tidsdelning, realtid med fast prioritet som capability och takgräns,
  senare reservation per period) och prioritetsarv i 0.5, och högupplösta engångstimrar, affinitet
  och låst minne i 0.6. Inget arbete med avbrott avstängda eller under schemaläggarens lås får ha
  obegränsad längd. Latens mäts i värsta fall och jitter, inte bara i medel. Det som byggs nu ska
  inte låsa fast 100 Hz-ticket eller 10 ms-upplösningen i något gränssnitt.
- **TLB-shootdown:** när en mappning tas bort på en kärna får de andra ett IPI (vektor 0xF0) och
  tömmer adressen ur sin TLB innan `unmap` returnerar. `unmap_range` tar bort ett helt område
  (högst 64 sidor åt gången) med en enda shootdown och lämnar sidorna först efteråt; kärnstackar
  frigörs så (DOS-035: en shootdown per sida väntar på alla kärnor en gång per sida). Kärnor som snurrar på ett lås med avbrott
  avstängda svarar ändå (`arch::smp_poll` i spinnslingan), annars kunde två kärnor vänta på varandra.
  **Ingen flytt mitt i (DOS-020):** `unmap` och `tlb_shootdown` håller avbrotten avstängda från
  borttagningen och den egna invalideringen till sista bekräftelsen, så kärnan som räknas som "jag"
  i masken är samma kärna hela vägen (kontrolleras, `shootdown_migrated`). `poll` läser, invaliderar
  och bekräftar också utan avbrott. **Tidsgräns (DOS-024):** står shootdownen helt still i 2 s (mätt med TSC,
  som fungerar med avbrott avstängda) stoppas kärnan med `tlb_shootdown_timeout` och masken över
  kärnorna som inte svarat. "Still" betyder ingen ny bekräftelse och, i kön, ingen ny förfrågan:
  att vänta länge på sin tur när alla svarar är inte ett fel (många virtuella kärnor på få
  värdkärnor). TSC mäts mot PIT så att felet bara kan göra tidsgränserna längre, aldrig kortare. `unmap` returnerar aldrig utan alla bekräftelser, så sidan frigörs
  aldrig. En kärna som stoppas (`halt`, panik) räknas inte längre och bekräftar det som väntar.
- **Panik med flera kärnor (DOS-021):** avbrotten stängs av och **en** kärna väljs atomiskt. Den
  stoppar övriga startade kärnor med riktade NMI (som kommer fram även med avbrott avstängda;
  parkerade kärnor får inget, de står på Limines tabeller) och väntar högst 100 ms på bekräftelse.
  En kärna som får panik efter den stoppas tyst; panik under paniken skriver en rad direkt på
  serieporten och stannar. Inget i felvägen väntar obegränsat på ett lås: händelseloggen försöker
  med gräns, testläget och nödutskriften skriver direkt på serieporten. Konsolens lås bryts **bara**
  om alla andra kärnor bekräftat att de stoppat; annars skrivs felet bara till serieporten. Samma väg
  används när en shootdown ger upp, eftersom kärnan som inte svarar kan hålla vilket lås som helst.
- **Misslyckad start av en kärna (DOS-023):** stackarna allokeras först och `CpuInfo` registreras
  sist. Misslyckas något lämnas det som tagits tillbaka, kärnan parkeras och dess index förbrukas
  inte, så nästa kärna startar som vanligt.
- **`sti; nop`:** `sti` verkar först efter nästa instruktion. Med bara `sti; ret` och sedan nästa
  låsets `cli` fick timeravbrotten nästan aldrig plats i QEMU (ca 4 per sekund i stället för 100 per
  kärna under stresstestet). `nop` efter `sti` ger ett garanterat fönster.

## Användarläge och processer (0.4)

- **Process = adressrymd + tråd.** `process::spawn` skapar en `AddressSpace`, kopierar programmets
  segment till nya sidor (via HHDM, innan de mappas, så att användarkod aldrig är skrivbar i
  användarrymden), mappar en stack (16 KiB under `0x7FFF_FFF0_0000`, skyddssida under) och startar
  en kärntråd som hoppar till ring 3 med `iretq`. Processen hålls av tråden i schemaläggaren och
  släpps när tråden städas bort, så inget ägt värde ligger kvar på kärnstacken som aldrig rullas
  tillbaka.
- **Avbilden kontrolleras före allt annat** (`process::check_image`, DOS-027, DOS-028): varje
  segment sidjusterat, minst en sida, inte både skrivbart och körbart, helt i användarhalvan med
  kontrollerad aritmetik (storlek och slut får inte flöda över), inga överlapp med andra segment
  eller med stacken och dess skyddssida (angränsande går bra), högst 16 segment och högst
  `MAX_PAGES_PER_PROCESS` sidor med stacken. Ingångspunkten måste ligga i ett körbart segment och
  är därmed kanonisk och i användarhalvan: `iretq` till en icke-kanonisk adress skulle annars ge #GP
  i ring 0. Inget allokeras och ingen tråd skapas förrän allt är godkänt.
- **GDT:** kärnkod, kärndata, användardata, användarkod (64-bitar), TSS. Ordningen är bunden av
  `syscall`/`sysret`. Ingen 32-bitars användarkod finns.
- **TSS per kärna:** `rsp0` = den körande trådens kärnstack, satt av schemaläggaren före varje
  trådbyte (samma värde i per-CPU-data för `syscall`). IST 1 dubbelfel, IST 2 NMI, IST 3
  maskinkontroll (DOS-025). Ingen I/O-bitmapp.
- **GS-bas och `swapgs`:** i kärnan pekar GS på per-CPU-data, i användarläge på användarens bas (0;
  inget anrop kan ändra den än). **CR4.FSGSBASE är uttryckligen av** på varje kärna och kontrolleras
  direkt (DOS-029): med den på kunde ring 3 sätta GS-basen själv (`wrgsbase`), till en adress i
  kärnhalvan, och undantagsstubben skulle ta den för kärnans. Systemanrop och hårdvaruavbrott byter med `swapgs` efter CS;
  undantagsstubben tittar på själva GS-basen (fungerar även i fönstret runt `swapgs`). `lfence` efter
  grenen (CVE-2019-1125).
- **Systemanrop (`syscall`/`sysret`):** `SFMASK` nollställer IF, TF, DF, AC, NT, IOPL och RF. Alla
  register utom `rcx`, `r11` (och returvärdena `rax`, `rdx`) bevaras. En returadress utanför
  användarhalvan avslutar processen i stället för `sysret` (icke-kanonisk RCX ger annars #GP i
  ring 0 med användarens stack på Intel, CVE-2012-0217). RFLAGS rensas från IOPL, NT, RF och VM.
- **Fel i användarläge** (sidfel, #GP, #UD …) avslutar processen och loggas som `USER_FAULT`; kärnan
  fortsätter. NMI, dubbelfel och maskinkontroll från användarläge räknas som kärnans/hårdvarans fel
  (de kör på IST-stackar som inte får lämnas genom ett trådbyte).
- **SMEP/SMAP** är på när CPU:n har dem: kärnan kan varken köra eller läsa användarminne av misstag
  (`crash smep`, `crash smap`). Systemanrop med pekare kopierar via rymdens lås och HHDM, aldrig med
  `stac` (MEMORY.md, Användarpekare).
- **Trådar i en process** (`thread_create`, `thread_exit`): `exit` sätter processens status, och
  övriga trådar avslutas vid nästa systemanrop eller avbrott i användarläge (minst var 10:e ms med
  timern). Processen räknas som slut när status är satt och alla trådar avslutats. Vem som är sista
  tråd avgörs av själva nedräkningen (compare-exchange), och den sista sätter status (`Exited(0)` om
  ingen satts förut) innan räknaren når 0 (DOS-030): 0 trådar betyder alltid att status finns.
- **Flyttal och SIMD är avstängda i användarläge** (CR0.EM, utan CR4.OSFXSR/OSXSAVE) tills
  tillståndet sparas per tråd: x87 ger #NM och SSE/AVX #UD, så processen avslutas i stället för att
  kunna läsa en annan process register. Kärnan själv använder inga flyttal.
- **Begränsningar i 0.4:** minne bara på fasta adresser och utan körbart (JIT kommer med
  capabilities); ingen PCID (varje byte av rymd tömmer TLB:n); shootdown till alla kärnor; inga
  flyttal i program (se ovan).

## Synkronisering (0.3)

Regler för all kod i kärnan (`kernel/src/sync.rs`):

| Regel | Hur det upprätthålls | Test |
|---|---|---|
| Ett lås stänger av avbrotten på sin CPU tills **alla** lås och avbrottsskydd där är släppta, i vilken ordning som helst | räknare per CPU (`IrqGuard`): första skyddet sparar läget, sista återställer det | självtest `irq_nesting` |
| Ett lås kan inte släppas på en annan CPU än där det togs | `Guard` och `IrqGuard` är inte `Send` | kontroll vid kompilering i `sync.rs` |
| Ingen frivillig schemaläggning (`yield_now`, `sleep_ms`, `exit`) med ett lås hållet | räknaren måste vara noll, annars stoppas kärnan (`schedule_with_lock`) | `crash:yield_locked` |
| Per-CPU-tillstånd delas aldrig mellan kärnor | kärnindex kontrolleras mot `MAX_CPUS` (16), ingen modulo. Ett index utanför stoppar kärnan (`cpu_index_out_of_range`). SMP-starten får inte starta fler kärnor än så (DOS-012) | självtest `cpu_index` |
| Avbrottsläget hör till tråden | sparas på trådens stack vid trådbyte, nollställs för nya trådar | alla trådtester |
| Avbrottsräknaren kan inte nollställas eller skrivas över av säker kod (DOS-019) | `save_for_switch`, `restore_after_switch` och `reset_for_new_thread` är `unsafe` med uttryckliga villkor och används bara av schemaläggaren; `IrqSaved` går inte att skapa, kopiera eller klona utanför `sync`, och det finns ingen konstant för "inga skydd". Anrop med avbrott påslagna stoppar kärnan (`switch_state_misuse`) | `tests/compile_fail.sh`, `crash:switch_state` |
| Ingen allokering med avbrott avstängda i schemaläggaren | förallokerad trådtabell | granskning |
| Ingen läsning av låst data utan lås | `Mutex::peek` finns inte längre, felhanteraren läser atomiska fält | granskning |
| Schemaläggarens data delas säkert mellan kärnor (DOS-003) | spinnlås + lokala avbrott av, hålls över trådbytet, `on_cpu` | självtest `smp`, `spawn_smp`, `stress-bios` |
| Sidtabellerna nås minnessäkert av flera kärnor och av processorn (DOS-014) | posterna är `AtomicU64` via delade referenser, aldrig `&mut`; `map`/`unmap` under lås; `translate` läser utan lås, men bara kärnhalvan (de tabellerna frigörs aldrig, och PML4-posterna är frysta efter uppstarten); användarhalvans tabeller frigörs och nås bara med adressrymdens lås (0.4, MEMORY.md); A/D-bitarna bevaras (bara `store` i icke-närvarande poster, `swap` vid borttagning) | självtest `paging_smp` (alla kärnor samtidigt, granskning parallellt) |
| `audit` allokerar aldrig med sidtabellslåset taget | bufferten reserveras före låset; räcker den inte släpps låset och genomgången görs om | självtest `paging_smp` (`audit_with_capacity(1)` ger samma svar) |
| Bootladdarens minne återtas inte när en kärna kan använda det (DOS-015) | AP räknas fri först efter egen GDT/IDT; parkerad kärna stoppar återtagningen | testfall `parked-bios-smp20` (inget återtaget), självtest `reclaim` |
| En stack frigörs aldrig medan en kärna står på den | `reap` kräver död tråd, `on_cpu` av, och att ingen kärna har den som nuvarande eller föregående | självtest `spawn_smp` (räknaren `stack_violations` ska vara 0, och kontrollen ska svara ja för en tråd som kör) |

Låsordning (ta aldrig ett lås till vänster medan du håller ett till höger): `mm::stack` →
sidtabellerna → `mm::frame`, och heapen → sidtabellerna → `mm::frame`. `audit` allokerar bara
utan sidtabellslåset. TLB-shootdown sker efter att sidtabellernas lås släppts men innan `unmap`
returnerar, och väntar på de andra kärnorna, som svarar även medan de snurrar på ett lås. En kärna
som granskar (`audit`) med låset taget svarar när granskningen är klar.
Händelseloggen och konsolen tas sist och håller inga andra lås. Schemaläggarens lås tas aldrig
samtidigt som något annat lås: med det taget tas inga andra, och frivilliga trådbyten med ett lås
hållet stoppas (ovan), så det kan inte heller tas medan ett annat hålls.

**Minnesmodellen (princip):** gemensam kärnkod får aldrig förutsätta x86:s minnesmodell (TSO).
Synkronisering ska vara korrekt enligt Rusts minnesmodell, så att den håller även på svagt ordnade
arkitekturer som AArch64, och `unsafe` får aldrig användas för att kringgå det. I praktiken: data
mellan kärnor går bara via atomiska typer eller lås, aldrig via vanliga variabler eller `volatile`.
Ta ett lås och läsa publicerad data görs med `Acquire`. Släppa ett lås och publicera initierad data
görs med `Release`. Oberoende räknare (statistik) får använda `Relaxed`. `volatile` är bara till för
enhetsregister (MMIO). Vilka barriärer det blir (inga extra på x86, `LDAR`/`STLR` eller `DMB` på ARM)
avgör kompilatorn. Arkitekturens egenheter (som `sti; nop` ovan) stannar i `arch/` och dokumenteras där.

## Kärnor: identitet, topologi och plan

Per kärna finns tre slags data, logiskt åtskilda eftersom de ändras olika ofta och av olika kod.
Det är en ansvarsfördelning, inte tre allokeringar:

| Slag | Innehåll | Var | Ändras |
|---|---|---|---|
| `CpuInfo` | internt index (`cpu_id`), hårdvaru-id (`hw_id`: APIC-ID, senare MPIDR), sockel, kärna, SMT-tråd, L2- och LLC-domän, NUMA-nod, kapacitet | `kernel/src/cpu.rs` | en gång, vid start, sedan bara läsning utan lås |
| CPU-lokalt | avbrottsnästling (`sync`), index och avbrottsräknare (`arch::smp`), per-CPU-basregister (GS_BASE, senare TPIDR_EL1) | `sync`, `arch` | hela tiden, bara av kärnan själv, en cache-rad per kärna |
| Schemaläggning | nuvarande och föregående tråd, senare körkö och belastning | `sched` | under schemaläggarens lås |

Topologin är `None` tills den faktiskt lästs in. `None` betyder "okänt", inte "alla delar samma
cache", vilket 0 hade kunnat tolkas som. Kapaciteten är 1024 för alla kärnor (samma skala som Linux:
den snabbaste kärnan har 1024). Schemaläggaren använder ingenting av detta än.

**Hur kärnorna startas är en sak för arkitekturlagret.** På x86_64 startar Limine dem (INIT/SIPI och
trampolinen till 64 bitar sköts av Limine). På AArch64 kan Limine göra motsvarande med PSCI. Resten
av kärnan ser bara `crate::cpu` och `arch::smp`: index, `CpuInfo`, IPI och TLB-shootdown.

| | x86_64 | AArch64 |
|---|---|---|
| Hårdvaru-id | APIC-/x2APIC-ID | MPIDR_EL1 (affinitetsfälten) |
| Topologi | ACPI MADT, PPTT, SRAT, CPUID | ACPI eller Device Tree |
| Start | Limine (INIT/SIPI) | Limine eller PSCI |
| Lokala avbrott, IPI | Local APIC | GIC, SGI |
| Timer | LAPIC-timer | ARM Generic Timer |
| CPU-lokal data | GS_BASE | TPIDR_EL1 |

Plan i faser (ingen ändring av färdplanen, faserna läggs in där de passar):

| Fas | Innehåll | När |
|---|---|---|
| Symmetrisk SMP | alla kärnor lika, unika index, IPI, TLB-shootdown, korrekt minnesordning | klart i 0.3 |
| Topologi | fyll `CpuInfo` från MADT/PPTT/SRAT, CPUID eller Device Tree: SMT, cache, kluster, NUMA | efter stabil SMP |
| Cachemedveten schemaläggning | undvik onödig flytt mellan kärnor och cachedomäner | senare |
| Kapacitetsmedveten schemaläggning | P/E-kärnor, big.LITTLE, kluster med olika cache (X3D) | senare, testas för sig |
| Energimedveten schemaläggning | prestanda mot energi | betydligt senare |

Cache och kapacitet är skilda frågor och ska kunna byggas och testas var för sig. Ett enda
kapacitetstal räcker inte i längden: en kärna med mer cache är inte snabbare för allt, och SMT-trådar
delar exekveringsresurser. Därför finns fälten för topologi redan, men ingen logik som använder dem.

## Grafik, ärligt

En drivrutin för ett modernt grafikkort är bland det största som finns i ett OS. Väg: ramminne (finns)
→ virtio-gpu i QEMU → V3D på Pi 5 (öppen dokumentation och öppen Mesa-drivrutin finns) → AMD/NVIDIA
långt senare, möjligen via Linux-lagret.

## Utanför ett OS:s kontroll

Firmware-buggar och firmware-rootkits, tillverkarens Secure Boot-nycklar, Raspberry Pis RSA-baserade
bootkedja, CPU-buggar och mikrokod, stängd firmware i GPU/Wi-Fi/SSD/Intel ME/AMD PSP, fysiska
labbangrepp, och en användare som ger bort sin återställningsnyckel. Se
[THREAT_MODEL.md](THREAT_MODEL.md).

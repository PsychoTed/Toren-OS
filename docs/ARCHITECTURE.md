# Arkitektur: översikt

Status: målbild, reviderad 2026-12-08 (rev. 3, efter extern granskning). DESIGN.md säger *varför*,
det här säger *hur* på övergripande nivå, och detaljdokumenten nedan säger resten.

**Läget i dag (v0.2):** kärnan har egen minneshantering med W^X, KASLR och skyddssidor, och avbrott.
Men allt kör fortfarande i ring 0, det finns inga processer och inget användarläge. Skydden gör kärnan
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
| [CRYPTO.md](CRYPTO.md) | Algoritmer, nyckelhierarki, krypto-agilitet, kvantsäkerhet |
| [BOOT.md](BOOT.md) | Bootkedja, verifierad boot, uppdateringar, återställningsläge |
| [IDENTITY.md](IDENTITY.md) | Identiteter, ägarskap (User, Administrator, System Owner) |
| [COMPATIBILITY.md](COMPATIBILITY.md) | Linux-lager, Wine, emulatorer |
| [GUI.md](GUI.md) | Grafiskt gränssnitt och skrivbordsmiljö (koncept, inte beslut) |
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
  än: de kommer med processer.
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
  bootladdarens minne återtas. Varje kärna får egen GDT/TSS, IST-stack, LAPIC-timer, startstack (som
  blir dess tomgångstråd) och per-CPU-data via GS-basen. Högst 16 kärnor (`sync::MAX_CPUS`):
  överskjutande kärnor, eller kärnor som inte får stackar, parkeras med avbrott avstängda på
  kärnans egna sidtabeller och startas aldrig (DOS-012). Händelsen `SMP_STARTED` säger hur många som
  startade av hur många som fanns. Har inte alla AP:er lämnat bootladdarens stack och sidtabeller
  inom 1 s återtas det minnet inte alls (varning i `MEMORY_RECLAIMED`): hellre 1–2 MiB kvar i
  reserv än en kärna som kör i minne som delats ut igen.
- **En gemensam kö, ett lås.** Schemaläggarens data (trådtabellen och varje kärnas nuvarande och
  föregående tråd) skyddas av ett spinnlås som alltid tas med lokala avbrott avstängda (DOS-003).
  Låset hålls *över* trådbytet och släpps av tråden som tar över, och den gamla tråden är markerad
  `on_cpu` tills dess, så ingen annan kärna kan välja den eller frigöra dess stack innan registren är
  sparade. `reap` dubbelkollar mot alla kärnors nuvarande och föregående tråd. Per-CPU-köer kommer
  när ett lås blir en flaskhals.
- **TLB-shootdown:** när en mappning tas bort på en kärna får de andra ett IPI (vektor 0xF0) och
  tömmer adressen ur sin TLB innan `unmap` returnerar. Kärnor som snurrar på ett lås med avbrott
  avstängda svarar ändå (`arch::smp_poll` i spinnslingan), annars kunde två kärnor vänta på varandra.
- **`sti; nop`:** `sti` verkar först efter nästa instruktion. Med bara `sti; ret` och sedan nästa
  låsets `cli` fick timeravbrotten nästan aldrig plats i QEMU (ca 4 per sekund i stället för 100 per
  kärna under stresstestet). `nop` efter `sti` ger ett garanterat fönster.

## Synkronisering (0.3)

Regler för all kod i kärnan (`kernel/src/sync.rs`):

| Regel | Hur det upprätthålls | Test |
|---|---|---|
| Ett lås stänger av avbrotten på sin CPU tills **alla** lås och avbrottsskydd där är släppta, i vilken ordning som helst | räknare per CPU (`IrqGuard`): första skyddet sparar läget, sista återställer det | självtest `irq_nesting` |
| Ett lås kan inte släppas på en annan CPU än där det togs | `Guard` och `IrqGuard` är inte `Send` | kontroll vid kompilering i `sync.rs` |
| Ingen frivillig schemaläggning (`yield_now`, `sleep_ms`, `exit`) med ett lås hållet | räknaren måste vara noll, annars stoppas kärnan (`schedule_with_lock`) | `crash:yield_locked` |
| Per-CPU-tillstånd delas aldrig mellan kärnor | kärnindex kontrolleras mot `MAX_CPUS` (16), ingen modulo. Ett index utanför stoppar kärnan (`cpu_index_out_of_range`). SMP-starten får inte starta fler kärnor än så (DOS-012) | självtest `cpu_index` |
| Avbrottsläget hör till tråden | sparas på trådens stack vid trådbyte, nollställs för nya trådar | alla trådtester |
| Ingen allokering med avbrott avstängda i schemaläggaren | förallokerad trådtabell | granskning |
| Ingen läsning av låst data utan lås | `Mutex::peek` finns inte längre, felhanteraren läser atomiska fält | granskning |

| Schemaläggarens data delas säkert mellan kärnor (DOS-003) | spinnlås + lokala avbrott av, hålls över trådbytet, `on_cpu` | självtest `smp`, `spawn_smp`, `stress-bios` |
| En stack frigörs aldrig medan en kärna står på den | `reap` kräver död tråd, `on_cpu` av, och att ingen kärna har den som nuvarande eller föregående | självtest `spawn_smp` (räknaren `stack_violations` ska vara 0, och kontrollen ska svara ja för en tråd som kör) |

Låsordning (ta aldrig ett lås till vänster medan du håller ett till höger): `mm::stack` →
sidtabellerna → `mm::frame`, och heapen → sidtabellerna → `mm::frame`. TLB-shootdown sker inifrån
sidtabellernas lås och väntar på de andra kärnorna, som svarar även medan de snurrar på ett lås.
Händelseloggen och konsolen tas sist och håller inga andra lås. Schemaläggarens lås tas aldrig
samtidigt som något annat lås: med det taget tas inga andra, och frivilliga trådbyten med ett lås
hållet stoppas (ovan), så det kan inte heller tas medan ett annat hålls.

## Grafik, ärligt

En drivrutin för ett modernt grafikkort är bland det största som finns i ett OS. Väg: ramminne (finns)
→ virtio-gpu i QEMU → V3D på Pi 5 (öppen dokumentation och öppen Mesa-drivrutin finns) → AMD/NVIDIA
långt senare, möjligen via Linux-lagret.

## Utanför ett OS:s kontroll

Firmware-buggar och firmware-rootkits, tillverkarens Secure Boot-nycklar, Raspberry Pis RSA-baserade
bootkedja, CPU-buggar och mikrokod, stängd firmware i GPU/Wi-Fi/SSD/Intel ME/AMD PSP, fysiska
labbangrepp, och en användare som ger bort sin återställningsnyckel. Se
[THREAT_MODEL.md](THREAT_MODEL.md).

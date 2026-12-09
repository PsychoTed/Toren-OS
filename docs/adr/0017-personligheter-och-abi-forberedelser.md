# ADR-0017: Lagermodell för program, Linux som personlighet och sju ABI-förberedelser

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-09

## Sammanhang

ABI v0 byggs i 0.4 och capabilities och IPC i 0.5. Linux-kompatibilitet ligger långt fram i
färdplanen, men flera val i kärnans ABI avgör om den alls går att bygga utan att kärnan görs om.
En utredning (2026-12-09) jämförde översättningslager (FreeBSD:s Linuxulator, gVisor, Asterinas,
illumos LX, WSL1), Linux i virtuell maskin och omkompilering mot ett eget POSIX-lager, och vad
Proton (Wine, DXVK, VKD3D-Proton) kräver av "Linux".

De viktigaste fynden:

- **Ett IPC-hopp per systemanrop är för dyrt.** Även seL4:s IPC (anrop + svar ≈ 1 340 cykler på
  Skylake) kostar ungefär lika mycket som ett helt Linux-systemanrop (`getpid` ≈ 670–770 cykler).
  gVisor, som skickar varje anrop till en separat "kärna" i användarläge, mäter 2,2–2,8× dyrare
  systemanrop och 12–216× dyrare filöppning (HotCloud 2019).
- **Linux-ABI:t är stort.** Asterinas behöver 240+ systemanrop för att köra Firefox, och Proton
  kräver dessutom futex_waitv/ntsync, 32-bitarskod, `/proc`, `/sys`, namespaces och GPU-ioctl:er.
- **Vissa primitiv går inte att lägga till i efterhand utan att ändra kärnans grundstruktur:**
  hur ett systemanrop väljer tabell, hur fel levereras till användarläge, hur trådar väntar, hur
  adressrymder klonas och vilka register som sparas per tråd.

## Beslut

### Tre lager för program

1. **Minimal kärna:** capabilities, minnesmappning, trådar, tid, och IPC (synkront anrop/svar,
   notifiering, delade köer enligt [IPC.md](../IPC.md)). Oförändrat från ADR-0003 och ADR-0004.
2. **Egna program:** POSIX via **mlibc** (rent `sysdeps`-lager per OS, används redan på mikrokärnan
   Managarm) ovanpå systemanrop och IPC, och ett **eget Rust `std`-target** ovanpå samma lager.
   Omkompilering är det normala sättet att få in befintlig programvara.
3. **Oförändrade Linuxprogram:** via en **Linux-personlighet** per process.

**Förfining från utredningen** (inte med i den ursprungliga skissen, där personligheten var en tjänst
som tog emot varje anrop): översättningen körs **i Linuxprogrammets egen process**, i stil med
Fuchsias Starnix i "restricted mode". Kärnan hanterar ett litet antal heta anrop direkt (vänta/väcka,
minne, trådar, avslut), allt annat reflekteras till en Linux-runtime i samma process, och delade
tjänster används bara för tillstånd som är gemensamt för flera processer (pid-tabell, `/proc`-vy,
`fork`-bokföring, Unix-sockets). Det ger inget IPC-hopp på den heta vägen. Runtimen har inga fler
capabilities än programmet självt, så säkerheten blir inte sämre än för ett eget program.

En Linux-VM är reserv för det som aldrig fungerar i personligheten. Den byggs inte nu.

### Sju krav på ABI:t, från början

| # | Krav | Vad det innebär | Senast |
|---|---|---|---|
| 1 | **Personlighet per process** | Processen har ett fält som väljer systemanropstabell. 0 = eget ABI. 1 är reserverat för Linux. Okänd personlighet eller okänt nummer ger `NOT_SUPPORTED`. Kostnaden är en laddning per anrop | 0.4 |
| 2 | **Uppanrop (upcall) till användarläge** | Kärnan kan spara en tråds registerkontext och fortsätta i en hanterare som processen registrerat, för fel, reflekterade systemanrop och senare signaler. Utan registrerad hanterare gäller dagens beteende: processen avslutas och `USER_FAULT` loggas | 0.5 |
| 3 | **Vänteprimitiv på användaradress** | Futex-liknande: vänta tills ett 32-bitarsord ändrats, och väcka. **Vänta på flera ord i ett anrop** från början. Nycklar som fungerar även i delat minne. Absolut tidsgräns i monoton tid. Requeue får komma senare | 0.5 |
| 4 | **Tidssida** | En skrivskyddad sida i varje process med parametrar för att räkna TSC till nanosekunder, skyddad med en sekvensräknare. Adressen står i startblocket. Program läser tiden utan systemanrop; `clock_get` finns kvar som reserv och för hårdvara utan pålitlig TSC. En Linux-vDSO byggs som ett tunt skal ovanpå | 0.5 |
| 5 | **Minnesobjekt med kloning och delning** | Minne är objekt (capabilities) som kan mappas i flera rymder och **klonas med kopiering-vid-skrivning**. Eget API har fortsatt bara `spawn` (ingen `fork`, se [MEMORY.md](../MEMORY.md)), men personligheten måste kunna emulera `fork` utan att kopiera allt minne | 0.6 |
| 6 | **Trådtillstånd som inte stänger dörrar** | FS- och GS-bas per tråd som program får sätta. XSAVE-område av den storlek CPU:n kräver (AVX, AVX-512) när flyttal slås på i användarläge. **En plats i GDT:n reserveras för 32-bitars användarkod** (se nedan). En systemanropsväg från 32-bitarsläge byggs inte nu men får inte göras omöjlig | 0.4 (FS/GS, GDT), med FPU-sparningen (XSAVE) |
| 7 | **Ett väntanrop för allt** | Notifieringar och delade köer (IPC.md) och vänteorden från punkt 3 ska kunna väntas på i *ett och samma* anrop. Det är grunden för `epoll`, `eventfd`, NT-synkronisering (Wine) och programs huvudloopar | 0.5 |

**32-bitarsplatsen i GDT:n.** I dag är ordningen kärnkod, kärndata, användardata, användarkod
(64-bitar), TSS, och `sysret` pekar ut kärndata som "32-bitars användarkod" (platsen används aldrig,
eftersom kärnan bara gör 64-bitars `sysret`). Ett 32-bitars kodsegment läggs därför i en ny plats
efter TSS:en när det behövs, och 32-bitarsprogram går in och ut via `iretq`, inte `sysret`. Inget i
dagens ordning behöver ändras. Ordningen får inte heller ändras så att den möjligheten försvinner.

**Inte beslutat nu:** vilken Linux-version personligheten rapporterar, `/proc` och `/sys`, namespaces,
hur GPU:n görs tillgänglig, och vilka Linux-anrop som stöds. De tas när den första Linux-milstolpen
börjar ([COMPATIBILITY.md](../COMPATIBILITY.md)).

## Alternativ som övervägdes

- **Personligheten som en tjänst som tar emot varje Linux-anrop via IPC:** renast för en mikrokärna,
  men gVisor visar kostnaden (se Sammanhang). Valdes bort för den heta vägen; tjänster används bara
  för delat tillstånd.
- **Linux-ABI:t direkt i kärnan** (Linuxulator, WSL1, Asterinas): snabbast, men flyttar hundratals
  anrop och Linux-semantik in i ring 0, i strid med ADR-0003.
- **Bara Linux i en virtuell maskin:** nästan full kompatibilitet, men kräver en hypervisor, mer
  minne, och löser inte GPU-frågan av sig själv. Behålls som reserv.
- **Bara omkompilering (inget Linux-lager):** billigast, men stänger ute allt utan källkod, som
  Steam och spel.
- **musl i stället för mlibc för egna program:** musl förutsätter Linux-systemanrop och Linux-semantik
  i hela biblioteket, så en port till ett eget ABI blir i praktiken en omskrivning. musl används i
  stället som testmål för Linux-personligheten (statiskt länkade program).
- **WebAssembly-runtime i kärnan:** bryter mot W^X utan undantag i kärnan (ADR-0015) och mot
  mikrokärneprincipen. En Wasm-runtime som vanligt program med JIT-capability är fortfarande möjlig.

## Konsekvenser och accepterade nackdelar

- Kärnan får några fler primitiv tidigare än annars (uppanrop, vänta-på-flera, tidssida,
  minnesobjekt). Var och en behövs också av egna program (JIT, GC, mutexar, tid utan systemanrop,
  delat minne), så inget byggs bara för Linux.
- Linux-runtimen i processen kan inte skydda sig mot programmet den översätter. Det är avsiktligt:
  den har samma rättigheter som programmet, så ett fel där ger inget programmet inte redan hade.
- Det egna Rust `std`-targetet kräver i praktiken `-Zbuild-std` (nightly) eller att targetet tas in i
  rustc. Det krockar med ADR-0001 (stabil Rust) för just det bygget tills det är löst. Kärnan påverkas
  inte.
- Proton är fortfarande långt borta. Det största hindret är GPU-stacken (Vulkan 1.4 via Mesa kräver en
  kärndrivrutin med Linux DRM-gränssnittet), inte systemanropen. Spel med antifusk på kärnnivå antas
  aldrig fungera.
- Tidpunkterna i tabellen är krav på när primitivet senast ska finnas, inte en ändring av
  [ROADMAP.md](../ROADMAP.md).

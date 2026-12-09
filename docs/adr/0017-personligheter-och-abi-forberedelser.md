# ADR-0017: Lagermodell för program, Linux som personlighet och tio krav på ABI och kompatibilitet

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

- **Ett IPC-hopp per systemanrop kan bli dyrt.** Siffrorna nedan är *illustrationer* från andra
  system och hårdvara, inte förutsägelser för Disruption OS: seL4:s IPC (anrop + svar ≈ 1 340 cykler
  på Skylake) är i samma storleksordning som ett helt Linux-systemanrop (`getpid` ≈ 670–770 cykler),
  och gVisor, som skickar varje anrop till en separat "kärna" i användarläge, mätte 2019 2,2–2,8×
  dyrare systemanrop och 12–216× dyrare filöppning. Vår faktiska kostnad mäts med prestandasviten i
  krav 9 innan något flyttas in i kärnan.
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
Fuchsias Starnix i "restricted mode". Kärnan kan hantera ett litet antal heta anrop direkt
(vänta/väcka, minne, trådar, avslut), allt annat reflekteras till en Linux-runtime i samma process,
och delade tjänster används bara för tillstånd som är gemensamt för flera processer (pid-tabell,
`/proc`-vy, `fork`-bokföring, Unix-sockets). Målet är inget IPC-hopp på den heta vägen. Vilka anrop
som faktiskt hamnar i kärnan avgörs av mätningar (krav 9), inte av den här skissen. Runtimen har inga
fler capabilities än programmet självt (krav 10).

Kärnan behöver inte veta vilket språk ett program är skrivet i, bara vilket kontrakt (personlighet)
det förväntar sig: eget ABI, Linux, eller framtida personligheter.

En Linux-VM är reserv för det som aldrig fungerar i personligheten. Den byggs inte nu.

### Tio krav, från början

Krav 1–7 gäller ABI:t och har användning även för egna program, så inget av dem byggs bara för
Linux. Krav 8–10 gäller hela kompatibilitetslagret. Det som låses är **beteendet och
säkerhetskontraktet**, inte implementationen: hur kärnan internt väljer tabell, hur sidor eller köer
är organiserade och liknande får ändras efter mätningar.

| # | Krav | Vad det innebär | Senast |
|---|---|---|---|
| 1 | **Personlighet per process** | Varje process har exakt en personlighet som bestäms när den skapas och aldrig byts av processen själv. 0 = eget ABI, 1 är reserverad för Linux. Okänd personlighet eller okänt anrop ger `NOT_SUPPORTED`, aldrig ett anrop i en annan personlighet. Personligheten ändrar *aldrig* vilka capabilities processen har. Hur kärnan väljer tabell (en pekare per process eller något annat) är inte låst | 0.4 |
| 2 | **Uppanrop (upcall) till användarläge** | Kärnan kan spara en tråds registerkontext och fortsätta i en hanterare som processen registrerat, för fel, reflekterade systemanrop och senare signaler. Utan registrerad hanterare gäller dagens beteende: processen avslutas och `USER_FAULT` loggas. **Säkerhetskontraktet nedan gäller från första versionen** | 0.5 |
| 3 | **Vänteprimitiv på användaradress** | Futex-liknande: vänta tills ett 32-bitarsord ändrats, och väcka. **Vänta på flera ord i ett anrop** från början. Nycklar som fungerar även i delat minne. Absolut tidsgräns i monoton tid. Requeue får komma senare | 0.5 |
| 4 | **Tidssida (vDSO)** | En skrivskyddad sida i varje process med parametrar för att räkna TSC till nanosekunder, skyddad med en sekvensräknare. Adressen står i startblocket. Program läser tiden utan systemanrop; `clock_get` finns kvar som reserv och för hårdvara utan pålitlig TSC. En Linux-vDSO byggs som ett tunt skal ovanpå | 0.5 |
| 5 | **Minnesobjekt med kloning och delning** | Minne är objekt (capabilities) som kan mappas i flera rymder och **klonas med kopiering-vid-skrivning**. Eget API har fortsatt bara `spawn` (ingen `fork`, se [MEMORY.md](../MEMORY.md)), men personligheten måste kunna emulera `fork` utan att kopiera allt minne | 0.6 |
| 6 | **Trådtillstånd som inte stänger dörrar** | FS- och GS-bas per tråd som program får sätta via ett systemanrop (se DOS-029 nedan). XSAVE-område av den storlek CPU:n kräver (AVX, AVX-512) när flyttal slås på i användarläge. **En plats i GDT:n reserveras för 32-bitars användarkod** (se nedan). En systemanropsväg från 32-bitarsläge byggs inte nu men får inte göras omöjlig | 0.4 (FS/GS via systemanrop, GDT), med FPU-sparningen (XSAVE) |
| 7 | **Ett väntanrop för allt** | Notifieringar och delade köer (komplettionsringar, IPC.md) och vänteorden från krav 3 ska kunna väntas på i *ett och samma* anrop. Det är grunden för `epoll`, `eventfd`, NT-synkronisering (Wine) och programs huvudloopar | 0.5 |
| 8 | **Behovsstyrd aktivering** | Linux-kompatibiliteten ingår som standard men är inaktiv i vila. Bara egna program: ingen Linux-runtime eller kompatibilitetstjänst körs och ingen minnesbudget är reserverad för den. Första Linuxprogrammet startar det som behövs, fler Linuxprogram återanvänder de delade tjänsterna, och när det sista avslutas kan tjänsterna stoppas och resurserna frigöras. Kärnans del (krav 1–7) håller inga trådar, tjänster eller reserverat minne när ingen använder Linux-personligheten | Från första Linux-milstolpen |
| 9 | **Mät innan något flyttas in i kärnan** | Funktionalitet flyttas inte in i kärnan på grund av teoretiska vinster eller andras benchmarks. En prestandasvit läggs till när IPC och användarläget finns (se nedan), och varje förslag om en ny snabbväg i kärnan motiveras med mätningar från den | Sviten när IPC finns (0.5) |
| 10 | **Oförändrad säkerhetsmodell** | Linuxprogram får aldrig fler privilegier än egna program och kan aldrig kringgå capability-systemet. Allt Linux-lagret visar (filsystem, `/proc`, nätverk, enheter) är en vy av det processen redan fått som capabilities. `root`, `setuid` och liknande i Linux-världen ger inga rättigheter utanför den vyn | Alltid |

### Säkerhetskontrakt för uppanrop (krav 2)

Uppanrop är en ny säkerhetskritisk övergång mellan kärna och användarläge. Följande gäller från första
versionen, och varje punkt ska ha ett test (självtest eller kraschfall) när uppanrop byggs:

1. **Ingen privilegiehöjning vid återgång.** När hanteraren återvänder (motsvarigheten till
   `sigreturn`) läser kärnan den sparade kontexten från användarminne och **validerar varje fält som
   om det kom från en fiende**: CS och SS måste vara användarsegment (RPL 3) som processen får använda,
   RIP och RSP kanoniska och i användarhalvan, RFLAGS rensas från IOPL, NT, RF och VM enligt samma regler
   som `sysret`-vägen, och FS/GS-bas följer krav 6. Ogiltig kontext avslutar processen; den
   rättas aldrig tyst. Samma kontroller som `sysret`-vägen redan har (CVE-2012-0217) gäller.
2. **Egen stack för uppanrop.** Processen registrerar en separat stack för hanteraren (som
   `sigaltstack`). Kärnan kontrollerar att hela ramen ryms i den, i mappat och skrivbart användarminne,
   innan något skrivs. Räcker stacken inte, eller ligger den utanför, avslutas processen; kärnan skriver
   aldrig utanför den registrerade stacken.
3. **Nästling och rekursion.** Ett uppanrop får nästlas bara upp till ett fast tak (förslag: 8 nivåer).
   Ett fel *i* hanteraren medan den hanterar samma slags fel avslutar processen (som ett dubbelfel),
   så att ett trasigt program inte kan låsa en kärna i en oändlig loop.
4. **Fel i hanteraren** (sidfel, ogiltig instruktion) behandlas som fel i programmet: nytt uppanrop
   enligt taket ovan, annars avslutas processen och `USER_FAULT` loggas.
5. **Avbrutna systemanrop.** Ett blockerande anrop som avbryts av ett uppanrop returnerar en uttrycklig
   status till kärnans eget ABI (inte en dold omstart). Personligheten kan välja Linux-semantik
   (`EINTR` eller `SA_RESTART`) i runtimen; kärnan startar aldrig om ett anrop på eget initiativ med
   ändrade argument.
6. **Samtidiga händelser.** Uppanrop levereras till en bestämd tråd, i ordning, och köas i en begränsad
   kö per tråd (ingen obegränsad buffring i kärnan, IPC.md). Full kö ger en räknad förlust som
   hanteraren kan läsa, aldrig minnesbrist i kärnan. Under hanteraren är nya uppanrop av samma slag
   blockerade tills hanteraren återvänder eller uttryckligen tillåter dem.

### FS/GS-bas och DOS-029

Undantagsstubben avgör i dag om `swapgs` behövs genom att titta på själva GS-basen (ARCHITECTURE.md,
Användarläge). Det fungerar bara så länge program inte kan sätta en godtycklig GS-bas. Enligt
granskningsfyndet DOS-029 gäller därför:

- **FSGSBASE (CR4.FSGSBASE, instruktionerna `wrfsbase`/`wrgsbase`) är avstängt** tills kärnans
  hantering av `swapgs` är säker även när användarläget själv styr GS-basen (t.ex. genom att avgöra
  läget på annat sätt än via GS-basens värde, som Linux gör med "paranoid entry").
- FS/GS-bas per tråd (krav 6) införs först **via ett systemanrop** där kärnan validerar värdet
  (kanoniskt, i användarhalvan). Att senare slå på FSGSBASE kräver en egen ADR och test som visar att
  DOS-029 inte kommer tillbaka. Linux-personlighetens `arch_prctl` går genom samma systemanrop.

### Prestandasvit (krav 9)

Läggs till i testsviten när IPC och användarläget finns. Mäts i QEMU för trender och på riktig
hårdvara för absoluta tal, med resultat i samma historik som storleksmätningarna (TESTING.md):

| Mätvärde | Syfte |
|---|---|
| Eget systemanrop | Grundkostnad |
| Linux-anrop via snabbväg i kärnan | Översättningskostnad |
| Linux-anrop via uppanrop | Kostnad för reflektion till runtimen |
| IPC anrop + svar | Kommunikation mellan processer |
| Vänta/väcka (krav 3) | Synkronisering |
| Delat minne | Dataöverföring |
| Trådbyte | Schemaläggning |
| Tid via tidssidan | Tid utan systemanrop |
| Sidfel vid kopiering-vid-skrivning | Minnesdelning och processkloning |

### Licenspolicy för kompatibilitetsarbetet

- **In i vår kodbas:** bara kod under tillåtande licenser som är förenliga med MIT OR Apache-2.0 (t.ex.
  BSD, MIT, Apache-2.0, zlib), med notis i THIRD_PARTY_NOTICES.md. **Licensen verifieras för den
  specifika komponent, fil och version som återanvänds**, inte bara projektets huvudlicens.
- **MPL och CDDL** (t.ex. Asterinas, illumos LX): bara som inspiration för arkitekturen, ingen kod.
- **GPL:** ingen GPL-kod i Disruption OS egen kodbas. Förbudet gäller inte fristående program:
  GPL-applikationer, utvecklingsverktyg, testprogram (t.ex. LTP) och eventuella drivrutins-VM:ar med
  Linux behåller sina licenser och får köras och distribueras som separata program.
- **Testsviter** med tillåtande licens (t.ex. gVisors syscall-tester, Apache-2.0) ska återanvändas
  för att testa Linux-personligheten. Det är ett uttalat mål.

**32-bitarsplatsen i GDT:n.** I dag är ordningen kärnkod, kärndata, användardata, användarkod
(64-bitar), TSS, och `sysret` pekar ut kärndata som "32-bitars användarkod" (platsen används aldrig,
eftersom kärnan bara gör 64-bitars `sysret`). Ett 32-bitars kodsegment läggs därför i en ny plats
efter TSS:en när det behövs, och 32-bitarsprogram går in och ut via `iretq`, inte `sysret`. Inget i
dagens ordning behöver ändras. Ordningen får inte heller ändras så att den möjligheten försvinner.

**Proton** är ett mål för 1.x eller senare. Grunden är mekanismerna ovan, inte Proton-specifik kod.

**Inte beslutat nu:** vilken Linux-version personligheten rapporterar, `/proc` och `/sys`, namespaces,
vilka Linux-anrop som stöds, och vilka anrop som får snabbväg i kärnan (krav 9). De tas när den första
Linux-milstolpen börjar ([COMPATIBILITY.md](../COMPATIBILITY.md)). **GPU-strategin hålls öppen längre
än Linux-ABI:t**: egna drivrutiner, portade drivrutiner (via ett LinuxKPI-liknande lager), Magma, en
Linuxbaserad drivrutinsdomän och virtio-gpu (som första utvecklingsplattform) utreds separat före 0.12.

## Alternativ som övervägdes

- **Personligheten som en tjänst som tar emot varje Linux-anrop via IPC:** renast för en mikrokärna,
  men gVisors erfarenhet tyder på en betydande kostnad (se Sammanhang). Valdes bort som utgångspunkt
  för den heta vägen; tjänster används för delat tillstånd. Mätningarna i krav 9 kan ändra
  fördelningen.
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

- Uppanrop är en ny väg där en sparad kontext kommer från användarminne. Det är en känd källa till
  allvarliga fel i andra system, därav säkerhetskontraktet och kravet på test för varje punkt.
- Kärnan får några fler primitiv tidigare än annars (uppanrop, vänta-på-flera, tidssida,
  minnesobjekt). Var och en behövs också av egna program (JIT, GC, mutexar, tid utan systemanrop,
  delat minne), så inget byggs bara för Linux.
- Linux-runtimen i processen kan inte skydda sig mot programmet den översätter. Det är avsiktligt:
  den har samma rättigheter som programmet, så ett fel där ger inget programmet inte redan hade.
- Det egna Rust `std`-targetet kräver i praktiken `-Zbuild-std` (nightly) eller att targetet tas in i
  rustc. Det krockar med ADR-0001 (stabil Rust) för just det bygget tills det är löst. Kärnan påverkas
  inte.
- Proton är fortfarande långt borta. GPU-stacken (Vulkan 1.4 via Mesa kräver en kärndrivrutin med
  Linux DRM-gränssnittet) är ett av de största hindren, men Linux-ABI:t, synkroniseringen, containrar
  (pressure-vessel) och drivrutiner är tillsammans lika omfattande. Spel med antifusk på kärnnivå antas
  aldrig fungera.
- FSGSBASE förblir avstängt en tid, så att sätta FS/GS-bas kostar ett systemanrop (relevant för vissa
  runtimes och Wine). Det accepteras tills DOS-029 är löst.
- Tidpunkterna i tabellen är krav på när primitivet senast ska finnas, inte en ändring av
  [ROADMAP.md](../ROADMAP.md).

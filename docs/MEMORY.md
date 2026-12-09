# Minneshantering och avbrott

Första delen beskriver vad som faktiskt är byggt i v0.2. Andra delen ("Målbild") beskriver vart vi ska. Gränssnittet för pooler ska inte låsas förrän målbilden är genomtänkt.

## Uppstart

1. Limine laddar kärnan på en **slumpad adress** (KASLR). Kärnan är byggd som relokerbar
   (static PIE) och `limine.conf` har `kaslr: yes`. Utan båda delarna blir det ingen KASLR.
2. Egen GDT och TSS (Limines ligger i minne som ska kunna återtas).
3. **Buddy-allokatorn** byggs från Limines minneskarta: block om 4 KiB till 4 MiB, en byte
   metadata per sida, lediga listor lagras i de lediga sidorna själva. Block lämnas ut som ägda
   `PhysicalBlock` och kontrolleras när de frigörs (se Fysiska block nedan).
4. **Egna sidtabeller** byggs och laddas. Kärnan mappas sektion för sektion:
   kod = läs + kör, konstanter = bara läs, data = läs + skriv, aldrig kör.
   Allt RAM speglas (HHDM) som läs + skriv, aldrig kör, med 2 MiB-sidor där det går.
   Bildbufferten mappas write-combining (via PAT). Reserverade områden (enhetsregister,
   PCI-fönster) mappas inte i förväg, utan vid behov och okachat (`mm::map_phys`, se nedan).
   **Alla mappningar här är obligatoriska (DOS-018):** misslyckas en (slut på minne för en
   sidtabell, en sida redan mappad till en annan fysisk adress) stoppas uppstarten med
   `boot_map_failed`, område, adress och fel, **innan** CR3 byts. Den enda tillåtna överlappningen
   är två poster i minneskartan som delar en kantsida, och då bara om sidan redan pekar på samma
   fysiska adress. Före bytet kontrolleras dessutom varje sida i kärnans sektioner mot de nya
   tabellerna: rätt fysisk adress och exakt rätt rättigheter. Testfall `boot-map-fail` (BIOS och
   UEFI) med felinjektion.
5. Kärnan byter till en **egen stack med skyddssida** och fortsätter där.
6. Heap, sedan konsolens rutnät på heapen, ACPI (MADT), APIC, timer på 100 Hz, tangentbord och
   seriell port via avbrott.
7. **Bootladdarens minne återtas** (0.3, `mm::reclaim_bootloader`): det kärnan behöver från Limine
   (minneskarta, bootladdarens namn, kärnans adress) kopieras till heapen, och sedan lämnas Limines
   sidtabeller, minneskarta och startstack till buddy-allokatorn. I QEMU med 512 MiB är det ca 2,5 MiB
   (BIOS). Efter det stoppar `limine::Request::response` varje läsning av ett Limine-svar med en
   panik, eftersom minnet kan ha delats ut till annat: en sådan läsning är alltid en bugg.
   Ordningen är viktig: andra processorkärnor som startas via Limine väntar i bootladdarens minne,
   så SMP måste starta dem före återtagningen.

## Enhetsregister och fasta fysiska områden: `map_phys` (DOS-017)

`mm::map_phys(phys, len, flags)` mappar ett fysiskt område i HHDM (ACPI-tabeller, LAPIC, I/O APIC)
och returnerar `Result`:

- **Befintliga mappningar kontrolleras.** En sida som redan är mappad godtas bara om den pekar på
  samma fysiska sida, har **exakt** det begärda cacheläget, inte är körbar och har minst de begärda
  rättigheterna. Ett okachat enhetsregister får alltså aldrig en cachebar mappning och tvärtom
  (`Conflict`). En skrivbar mappning godtas när bara läsning begärts, eftersom RAM i HHDM alltid är
  läs + skriv. Cacheläget avkodas ur PAT-indexet; index som kärnan aldrig använder godtas inte.
- **Allt eller inget.** Hela området kontrolleras innan något ändras. Misslyckas sedan en mappning
  tas de sidor som just det anropet mappat bort igen (med TLB-shootdown), och befintliga sidor rörs
  inte. Ett eget lås (`MAP_PHYS`, före sidtabellerna i låsordningen) gör att inget annat ändrar
  fönstret under tiden.
- Körbart och användarläge vägras (`InvalidFlags`), liksom tomma områden, överströmning och
  områden utanför HHDM-fönstret (`InvalidRange`).
- Anroparna hanterar felet: en ACPI-tabell som inte kan mappas hoppas över, LAPIC och I/O APIC
  stoppar uppstarten med tydligt besked (utan dem finns ingen timer).
- Självtest `map_phys`: ny okachad mappning, samma igen, cachebar mot okachad (vägras),
  konflikt mitt i ett område (inget mappas), felinjektion vid andra nya sidan (det anropet mappat
  tas bort, befintlig sida orörd), RAM mot okachat, ogiltiga anrop.

## Heap och slab-cachar (0.3)

- **Heapen** (`mm::heap`) har en slumpad start i en egen del av adressrymden, en skyddssida före,
  växer i steg om 256 KiB och nollställer allt som frigörs. Stora allokeringar (över 1 KiB) använder
  `linked_list_allocator`. En tillväxt är allt eller inget (DOS-032): misslyckas en sida avmappas de
  som hann mappas (med TLB-shootdown) och lämnas tillbaka, så heapens slut och de mappade sidorna
  alltid stämmer och nästa försök kan lyckas när minnet räcker igen.
- **Allokeringsfel i systemanrop (DOS-033).** Ett systemanrop får inte stoppa kärnan för att heapen
  är full: allt som systemanrop allokerar görs fallibelt (`try_reserve`, `mm::try_box`) och blir
  `NO_MEMORY`. `vec!`, `Box::new` och liknande, som avbryter vid minnesbrist, används bara där ett
  fel ändå vore fatalt (uppstarten).
- **Slab-cachar** (`mm::slab`) för allokeringar upp till 1 KiB, i sju storleksklasser (16 till 1024
  byte). Varje slab är en sida om 4 KiB med ett litet huvud först och lika stora objekt efter, justerade
  till sin storlek. Allokering och frigöring tar konstant tid. Slab-sidorna lånas från heapen, så de
  får heapens slumpade placering och skyddssida. En helt tom slab lämnas tillbaka till heapen, utom en
  reserv per klass. Objekt nollställs när de frigörs. `mem -v` visar klasserna.
- En uppsättning cachar för hela systemet, skyddad av heapens lås. Per CPU kommer med SMP.
- **Känd begränsning:** heapen lämnar aldrig tillbaka sidor till buddy-allokatorn. Självtestet
  allokerar 2,4 MB i en `Vec`, och heapen stannar på ca 3,3 MiB efteråt. Slab-cacharna ändrar inte
  det, eftersom det är en stor allokering. Lösningen är att stora allokeringar (t.ex. 64 KiB och mer)
  mappas direkt med egna sidor och avmappas när de frigörs. Det görs när processer och minnestryck
  kommer, inte i 0.3.

## Fysiska block: ägarskap och kontroll (0.3, DOS-008)

- `frame::alloc_block(order)` ger ett `PhysicalBlock` (adress + storlek) som inte går att kopiera, och
  `free_block` tar det som värde. Fel storlek eller dubbel frigöring går inte att skriva med det.
- Där en mappning eller sidtabell äger sidan görs övergången uttrycklig: `into_raw()` lämnar ifrån
  sig ägarskapet och `unsafe fn free_raw(phys, order)` tar tillbaka det.
- **Kontroll vid frigöring:** metadatabyten per sida säger om sidan är början på ett allokerat block
  (och dess storlek), inne i ett allokerat block, ledig, eller inte hanterad alls. `free_raw` kräver
  början på ett allokerat block med exakt den storleken. Annars stoppas kärnan (`panic::bug`,
  `frame_double_free` eller `frame_invalid`) innan de fria listorna rörs. Ingen extra metadata, men
  varje sida i ett block skrivs när det delas ut och frigörs (högst 1024 byte för ett block om 4 MiB).
- Det allokatorn inte kan se: att någon annan fortfarande använder en sida som frigörs korrekt.
  Därför är `free_raw` unsafe.
- Testas av `crash:double_free` och `crash:bad_order` (ska stoppas) och självtestet `frame_ownership`.
- **Bootladdarens minne (DOS-022):** det finns ingen funktion som lägger till ett godtyckligt område
  som ledigt (`add_free` är borttagen). Vid start märks varje sida som minneskartan kallar
  bootladdarens återvinningsbara minne `RECLAIMABLE`, och `frame::reclaim_bootloader` lägger till
  exakt de sidorna, en gång. Kärnans avbild, allokatorns metadata och reserverat minne är
  `UNMANAGED` och kan aldrig hamna i de fria listorna. Funktionen (och `mm::reclaim_bootloader`) är
  `unsafe`: den som anropar lovar att ingen längre använder bootladdarens minne. Självtest `reclaim`
  (kärnans kod är `Unmanaged`, ett andra återtagande ger 0, märkningen stämmer även med parkerade
  kärnor) och kompileringskontroller.
- `heap` lämnar aldrig tillbaka sidor, och kärnhalvans sidtabeller frigörs aldrig: de behåller sina
  sidor via `into_raw`. `paging::translate` läser kärnhalvans tabeller utan lås och förutsätter just
  det (DOS-014). Användarhalvans tabeller frigörs däremot (0.4), och nås därför bara med lås, se
  Adressrymder nedan. JIT-allokeringen rullar tillbaka halvfärdiga block i stället för att läcka dem.

## Adressrymder per process (0.4)

Varje process får en egen **användarhalva** (PML4-posterna 0–255, adresserna under
`0x0000_8000_0000_0000`). **Kärnhalvan** (posterna 256–511) är gemensam: varje ny rymd kopierar
kärnans PML4-poster en gång, och tabellerna under dem delas.

- **Fryst kärnhalva.** Direkt efter att heapen startat skapas alla PML4-poster i kärnhalvan som
  kärnan någonsin behöver (heap, stackar, båda JIT-vyerna, HHDM för allt RAM och de första 4 GiB),
  och sedan skapas inga nya (`freeze_kernel_half`). Kopian i varje rymd blir alltså aldrig
  inaktuell. En mappning som skulle behöva en ny post vägras (`KernelSlotMissing`). Kostar 2 sidor
  (8 KiB) RAM i QEMU: JIT-vyernas tabeller skapades tidigare först vid första JIT-blocket.
  Begränsning: enhetsregister ovanför 4 GiB och utanför RAM (t.ex. 64-bitars PCI-fönster) kan inte
  mappas med `map_phys` förrän det behövs, och då som ett medvetet tillägg i frysningen.
- **Egna tabeller per rymd** (`arch::paging::UserTables`), som äger sina sidor, sina tabeller och
  sin rot, och lämnar tillbaka allt när rymden försvinner. Kärnans `map`, `unmap` och `translate`
  vägrar eller svarar inte för användarhalvan.
- **Lås och livslängd (ersätter antagandet i DOS-014 för användarhalvan).** Användarhalvans tabeller
  nås bara via `mm::addrspace::AddressSpace`, med ett lås per rymd (`translate`, `map`, `unmap`), och
  frigörs bara i `Drop` när sista `Arc` släppts. Ingen läsare kan alltså följa en pekare till en
  tabell som frigörs samtidigt.
- **Ingen kärna har roten laddad när den frigörs.** Schemaläggaren byter CR3 när en tråd i en annan
  rymd tar över, markerar den nya rymden som aktiv på kärnan **före** bytet och den gamla som lämnad
  **efter**. `Drop` stoppar kärnan (`address_space_active`) om någon kärna fortfarande är markerad.
  Utan PCID tömmer CR3-bytet alla icke-globala TLB-poster och sidtabellscacher, så en kärna som
  lämnat rymden har inget kvar av den. Med PCID (senare) måste det kompletteras med en tömning av
  rymdens PCID innan tabellerna frigörs.
- **`unmap` i en rymd:** posten tas bort under låset, sedan TLB-shootdown, och först därefter lämnas
  sidan tillbaka. Shootdownen går till alla kärnor tills vidare; att bara skicka till kärnorna i
  rymdens `active`-mask är en optimering för senare.
- **W^X och adressgränser:** en sida är aldrig både skrivbar och körbar (`WriteAndExecute`), och bara
  adresser i `0x1_0000..0x0000_8000_0000_0000` godtas (de första 64 KiB, som Linux `mmap_min_addr`,
  är aldrig mappade). Användarsidor är aldrig globala.
- **Fysisk W^X och användarkod (beslut):** en körbar användarsida är skrivbar för *kärnan* via HHDM,
  som allt RAM. Det bryter inte policyn: fysisk W^X utan undantag gäller kärnans egen kod, och
  programmet självt kan aldrig skriva i sin kod via något alias (JIT är det kontrollerade undantaget
  med capability). Att också ta bort HHDM-aliaset för användarkod är möjligt senare (som för kärnans
  avbild) men kräver att 2 MiB-sidor i HHDM delas upp.
- Självtest `address_space` (fryst kärnhalva, W^X, adressgränser, uppslag med lås, `unmap`, allt
  tillbaka efter `Drop`) och `address_space_smp` (trådar i samma rymd på varje kärna laddar rymdens
  rot och ser kärnhalvan, rymden är inaktiv överallt när de städats bort, allt minne tillbaka).

## Kärnstackar (0.3)

`mm::stack` delar ut kärnstackar (trådar, kärnans huvudstack, IST-stackarna för dubbelfel, NMI och
maskinkontroll).

- **Platser med fast gräns:** högst 128 stackar samtidigt, högst 32 sidor (128 KiB) per stack. Varje
  stack har en egen plats om 256 KiB i ett område på 32 MiB med slumpad start. Stacken ligger överst
  i sin plats och resten av platsen under den är alltid omappad, så skyddsområdet under en stack är
  minst 128 KiB.
- **Återanvändning:** en frigjord plats markeras ledig i en bitkarta och delas ut igen, lägsta lediga
  först. Sidorna avmappas innan platsen markeras ledig.
- **Fel i stället för panik:** `alloc` returnerar `Result`. Kapaciteten kontrolleras innan något
  ändras (`Full`), fel storlek vägras (`BadSize`), och misslyckas en sidallokering eller mappning
  halvvägs rullas de mappade sidorna tillbaka (`OutOfMemory`). Tillståndet är då detsamma som före
  anropet. `sched::spawn` skickar felet vidare till den som anropar.
- **Ägarskap i typen:** `alloc` ger ett `KernelStack` som inte går att kopiera eller klona, och
  `free` tar det som värde. Dubbel frigöring och frigöring av en godtycklig adress går alltså inte
  att skriva. Stackar som ska finnas kvar (huvudstacken, IST) görs permanenta med `leak`.
- **Det typen inte vet:** vilken stack en CPU står på. Schemaläggaren lämnar en tråds stack till
  `free` först när tråden är död och inte är den som kör (`sched::reap`). Med SMP kompletteras det med
  en kontroll av att ingen kärna kör tråden (steg 5).
- Låsordning: stackarnas lås tas före sidtabellerna och sidallokatorn, aldrig tvärtom.
- Självtestet `stacks` fyller alla platser och försöker en gång till, skapar och frigör 200 gånger
  (samma plats, alla sidor tillbaka), simulerar ett fel på tredje sidan, och kontrollerar storleks-
  gränserna och skyddsområdet.

## Per kärna (0.3, SMP)

Varje extra kärna kostar ca 66 KiB RAM (mätt, `ram_per_cpu_kib`; 0.3: ca 36 KiB): startstack 16 KiB
(blir kärnans tomgångstråd), tre IST-stackar à 16 KiB (dubbelfel, NMI och maskinkontroll, sedan 0.4
steg 2, DOS-025), egen GDT och TSS på heapen och en post i den statiska per-CPU-tabellen. NMI och #MC
får egna stackar för att de kan komma var som helst, även i systemanropets första och sista
instruktioner när `rsp` fortfarande är användarens. Stackarna görs permanenta (`KernelStack::leak`), eftersom kärnan aldrig stängs av.
En kärntråd kostar ca 16,5 KiB (`ram_per_thread_b`): 16 KiB stack plus trådens closure. Trådtabellen
(128 platser) allokeras en gång vid start.

## Konsolens minne

Fram till 0.3 var konsolens teckenrutnät en statisk tabell för 240x100 tecken, 8 byte per tecken:
188 KiB i kärnans avbild oavsett skärm. Nu allokeras rutnätet på heapen i exakt skärmens storlek, med
tecken och färg packade i 4 byte (1280x800 i QEMU: 158x36 tecken = 22 KiB). Kärnans avbild krympte
från 364 till 188 KiB.

## Säkerhet i minnet

| Skydd | Läge | Kontrolleras av |
|---|---|---|
| Virtuell W^X: ingen mappning både skrivbar och körbar | `map()` vägrar, och `audit()` går igenom alla tabeller | `selftest`, `security`, `crash wx` |
| Fysisk W^X: ingen körbar fysisk sida skrivbar via något alias | kärnans avbild speglas bara läsbart i HHDM, och `audit()` jämför alla skrivbara mappningar mot alla körbara fysiska sidor | `selftest`, `security`, `crash hhdm` |
| NX på all data, heap och stack | på | `crash nx` |
| WP: skrivskydd gäller även kärnan | på | `crash wx` |
| SMEP, SMAP, UMIP | på om CPU:n har dem (`-cpu max` i QEMU). Kärnan rör aldrig användarminne direkt | `security`, `crash smap`, `crash smep` |
| Program i användarläge kan inte stoppa kärnan | undantag i ring 3 avslutar processen (`USER_FAULT`); grindarna i IDT:n har DPL 0; ingen I/O-bitmapp | `selftest` (user_faults) |
| KASLR för kärnan, slumpad start för heap, stackar och JIT | på (RDRAND om det finns, annars TSC, som är svagt) | `security` |
| Skyddssidor under varje stack (minst 128 KiB omappat) och före heapen | på. Stackspill ger dubbelfel på en egen IST-stack med tydligt besked | `crash stack` |
| Första 4 KiB (och hela nedre halvan) omappad | på | `crash null` |
| Nollställning: sidor när de lämnas ut, heap och slab-objekt när de frigörs | på | `selftest` |
| Inga läsningar av bootladdarens minne efter återtagningen | `Request::response` ger panik | `selftest` (reclaim) |

## Tre nivåer av W^X (ADR-0015)

| Nivå | Definition | Gäller |
|---|---|---|
| Virtuell W^X | Ingen enskild mappning är både skrivbar och körbar. | Överallt. |
| Fysisk W^X | Ingen fysisk sida är körbar via en adress och skrivbar via en annan. | Kärnan, utan undantag. |
| Kontrollerat JIT-undantag | Samma fysiska sida har en skrivbar och en körbar vy. | Bara program med JIT-capability i användarläge. |

**Rättelse:** v0.2 hade bara virtuell W^X. Kärnkoden mappades läs + kör, men allt RAM, även kärnans
egen avbild, speglades läs + skriv via HHDM. Alla 14 kodsidor var alltså skrivbara via sitt
HHDM-alias, och `crash hhdm` kunde skriva i kärnkoden utan att något stoppade det. Felet hittades
efter en extern granskning. Nu speglas kärnans avbild bara läsbart, och `security` visar både den
virtuella och den fysiska granskningen. Kärnans JIT-test frigör sitt minne direkt, så vid normal
körning är antalet JIT-alias 0.

## W^X och kompatibilitet (JIT, emulatorer, Wine)

John lät mig välja policy, med villkoret att den inte ger djupa kompatibilitetsproblem senare.
Så här ser den ut:

1. **I kärnan: fysisk W^X utan undantag.** Ingen kärnkod behöver vara skrivbar, varken på sin egen adress
   eller via något alias.
2. **JIT (emulatorer, JavaScript, WebAssembly, .NET, Javas HotSpot): dubbelmappning.** Samma fysiska
   minne mappas två gånger: en skrivbar vy och en körbar vy, på olika adresser. Det finns redan
   (`mm::jit`) och testas av `selftest`, som skriver maskinkod via den ena vyn och kör den via den
   andra. .NET (sedan version 7) använder dubbelmappning som standard. Det andra W^X-kompatibla
   sättet, att växla en sida mellan skrivbar och körbar (som Firefox gör), är också tillåtet, eftersom
   sidan aldrig är både och samtidigt. Stora JIT-motorer klarar redan det ena eller andra, eftersom
   macOS på Apple Silicon (MAP_JIT) och OpenBSD kräver det. Att få skapa JIT-minne blir en
   capability, som på macOS där en app behöver ett tillstånd för MAP_JIT.
   Gränser (DOS-013): ett block är 1 till 16384 sidor (64 MiB), alla block ligger inom de första
   256 GiB av JIT-platserna, beräkningarna är kontrollerade mot överströmning, och ett försök som
   misslyckas mappar inget och lämnar tillbaka sitt adressutrymme om inget annat block tagits efter.
   Självtest `jit_limits`.
   **Ägarskap (DOS-016):** `JitBlock` har privata fält och skapas bara av `jit::alloc`, så säker kod
   kan inte förfalska ett block med godtycklig adress eller längd och få `write` eller frigöringen att
   röra annat minne. Blocket går inte att kopiera eller klona, är varken `Send` eller `Sync`, och
   frigörs när det släpps (`Drop`). Den körbara vyn tas bort först, och varje sida glöms av alla
   kärnors TLB:er (`unmap` väntar på bekräftelse) innan den lämnas tillbaka: ingen kärna kan hämta
   instruktioner ur en sida som delats ut igen. Kod som fortfarande kör i blocket får sidfel; att
   anropa koden är `unsafe` och den som gör det lovar att blocket lever under anropet. Självtest
   `jit_ownership`, kompileringskontroller i `tests/compile_fail.sh`.
   **Samtidighet (DOS-026):** `write` tar `&mut self`, så två skrivningar i samma block kan aldrig
   överlappa: det följer av lånereglerna och gäller även om blocket en dag skulle bli `Sync`. Att
   köra kod i blocket medan samma intervall skrivs om går bara via `rx_ptr` och ett `unsafe`-anrop,
   och den som anropar lovar att ingen kärna kör i intervallet som skrivs (som för all
   självmodifierande kod). Kompileringskontroller: blocket är inte `Sync`, och `write` går inte att
   anropa genom en delad referens eller medan en annan referens lever.
3. **Äldre program som kräver riktigt RWX-minne** (vissa Windows-program via Wine, gamla JIT:ar som
   anropar `mprotect(RWX)`): en uttrycklig capability per program, ungefär som OpenBSD:s `wxallowed`
   och macOS tillstånd för osignerat körbart minne. Den syns för användaren och ges aldrig som
   standard. Program som redan fungerar på härdade Linux-system (PaX MPROTECT, SELinux som nekar
   `execmem`) och OpenBSD fungerar utan den.
4. **ARM:** efter att kod skrivits måste instruktionscachen synkas (`arch::sync_icache`). Det är på
   plats i gränssnittet och görs när aarch64-porten kommer.

Slutsats: W^X stänger ingen dörr. Det värsta fallet (äldre RWX-program) får en synlig undantagsväg
per program i stället för att hela systemet blir svagare.

## Minnespooler

`pools` visar systemminnet och bildbufferten med egenskaper (cpu-synligt, enhetslokalt,
sammanhängande, write-combining). Bara systempoolen har en allokator än. Grafikdrivrutiner lägger
till VRAM-pooler senare, och program kommer att fråga efter egenskaper, inte efter hårdvara.

## Inte byggt än (medvetet)

- **IOMMU:** `security` visar om maskinen har en (ACPI-tabellerna DMAR/IVRS). Den används först när
  drivrutiner flyttar ut till användarläge (v0.6). QEMU: `-device intel-iommu`.
- **Minneskryptering (AMD SME/SEV, Intel TME):** `security` visar om CPU:n stöder det. SME kräver att
  firmware slagit på det och en C-bit i varje sidtabellspost. TME slås på i firmware och är då
  osynligt för OS:et.
- **Komprimerat minne (zram-liknande)** i stället för swap: kommer med processer och minnestryck.
  Ingen swap till disk alls som standard (läcker data och sliter SD-kort).
- **Slab-cachar per CPU** och **flera kärnor** (resten av 0.3).
- **Pekarautentisering och minnestaggning** (ARM PAC/MTE) finns inte i Pi 5:s Cortex-A76.

## Avbrott

- Gamla 8259-PIC:en flyttas undan och stängs av. Local APIC och I/O APIC tar över.
- Timern kalibreras mot PIT och tickar 100 gånger per sekund (`uptime`, `sleep`).
- Tangentbord och seriell port ger avbrott. Avbrottshanteraren lägger bara bytes i en låsfri
  ringbuffert, den skriver aldrig till skärmen och allokerar aldrig minne.
- När skalet väntar på en tangent sover processorn (`hlt`). I v0.1 snurrade den på 100 %.
  Uppmätt i QEMU: ungefär 1 % av en kärna när systemet står still.

---

# Målbild

## Hur hårdvaran ser ut

| Hårdvara | Minnesmodell |
|---|---|
| Stationär PC med grafikkort | RAM + separat VRAM över PCIe. CPU når VRAM via ett fönster (BAR), kopiering med DMA |
| Integrerad grafik (Intel, AMD APU) | Delat systemminne |
| Raspberry Pi 5 | Delat LPDDR4X mellan CPU och VideoCore VII. Linux reserverar ett sammanhängande område (CMA) för bildskärm och kamera |
| Apple Silicon | Unified memory |
| Flerprocessorsystem | NUMA: minne närmare vissa kärnor |
| Framtida acceleratorer (NPU m.fl.) | Potentiellt flera specialiserade pooler |

## Minnespooler med egenskaper

Program och drivrutiner frågar efter **egenskaper**, aldrig efter hårdvarutyp. Samma idé som Vulkans
memory heaps/types. I v0.2 har `Pool` fälten `kind`, `base`, `size`, `flags`. Målbilden är bredare, och
**gränssnittet ska kunna beskriva allt nedan även om bara en del används till en början**:

| Egenskap | Exempel |
|---|---|
| Storlek, fritt | |
| Synlighet per enhet | CPU, GPU, NPU, en viss PCIe-enhet: vilka kan läsa/skriva området, och via vilken väg |
| Enhetslokal | VRAM är lokalt för GPU:n |
| Sammanhängande | Krävs av enheter utan IOMMU (t.ex. delar av Pi 5:s bildskärm) |
| Koherent | Behöver cachen tömmas manuellt eller inte |
| Cachebar / write-combining | Bildbuffertar är write-combining |
| DMA-adresserbarhet | Vilket adressintervall en enhet kan nå (vissa enheter bara 32 bitar) |
| Åtkomstkostnad | Relativ latens från en viss CPU/enhet (NUMA-avstånd, PCIe) |
| Bandbredd | Ungefärlig, för att välja rätt pool för stora buffertar |
| NUMA-nod | |

Förfrågan blir t.ex. "CPU-skrivbar, GPU-läsbar, helst enhetslokal, under 4 GiB för DMA". Allokeraren
väljer pool. Öppen fråga: hur uttrycks "helst" (krav kontra önskemål) i ABI:t.

## Effektivitet

- **Allokerare:** buddy för sidor och slab-cachar för små objekt (finns), per CPU med SMP.
- **Nollkopiering:** delat minne mellan processer är en capability. Bildbuffert, filcache och
  nätverkspaket lämnas vidare utan kopiering. Det är det som gör IPC i en mikrokärna snabb nog
  (se [IPC.md](IPC.md)).
- **Stora sidor** (2 MiB, finns för HHDM) för kärnan och stora buffertar.
- **Ingen `fork()` i eget API**, `spawn()` i stället. `fork` tvingar fram överbokning och OOM-killer.
  Linux-lagret emulerar `fork` (se [COMPATIBILITY.md](COMPATIBILITY.md)).
- **Strikt minnesbokföring som standard** via minnesbudget-capabilities: ett program som fått minne har
  fått det på riktigt. Nackdel: lite mer reserverat än använt. Undantag kan behövas för Linux-lagret.
- **Komprimerat minne** i stället för swap till disk.
- **Signal om minnestryck** så att program kan släppa cachar innan något måste stoppas.

## Säkerhet (målbild utöver det som finns)

- ASLR för processer, skyddssidor runt trådstackar i användarläge.
- CET skuggstack på x86 där den finns. ARM: PAN/PXN. Cortex-A76 (Pi 5) saknar PAC, BTI och MTE.
- `unsafe` bara i listade och granskade moduler (K5 i SECURITY_MODEL.md). Rust tar bort den största
  buggklassen (ungefär 70 % av allvarliga säkerhetsbuggar i Chromium är minnesfel [1]) men är inget
  bevis.

## DMA-buffertar: ägande och livscykel (inför drivrutiner i användarläge)

Plan, inte byggt. Gäller från drivrutiner i användarläge och IOMMU (se ROADMAP). Återkallelse av
DMA-capabilities står i [CAPABILITIES.md](CAPABILITIES.md). Det här avsnittet beskriver bufferten själv.

**Ägande:** en DMA-buffert är ett minnesobjekt med exakt en ägande capability. Ägaren är drivrutinen
som fick den. Bufferten mappas bara in i den drivrutinens IOMMU-domän, aldrig i en annan enhets domän
utan en uttrycklig capability. Kärnans eget minne och sidor med nycklar mappas aldrig in i någon
enhetsdomän.

**Livscykel:**

| Steg | Vad som gäller |
|---|---|
| 1. Allokering | Hela sidor ur en pool med rätt DMA-adresserbarhet. Nollställda (K3) |
| 2. Mappning | In i drivrutinens IOMMU-domän, bara buffertens egna sidor, med minsta rättighet (bara läs eller bara skriv om det räcker) |
| 3. Användning | Enheten läser eller skriver via sin I/O-adress. Drivrutinen och eventuellt ett program delar bufferten via capabilities |
| 4. Avmappning | Mappningen tas bort i IOMMU och IOTLB (och enhetens egna översättningscacher vid ATS) töms. **Kärnan väntar tills tömningen är bekräftad** |
| 5. Nollställning | Bufferten nollställs om den kan ha innehållit klartext |
| 6. Återlämning | Först nu får sidorna återanvändas eller lämnas ut till någon annan |

**Regler:**

- **Ingen återanvändning före bekräftad avmappning.** Fördröjd tömning av IOTLB (som Linux "lazy"-läge)
  är inte tillåten för sidor som byter ägare, eftersom enheten under tiden kan nå minne som redan har en
  ny ägare. Thunderclap (NDSS 2019) visade att just sådana luckor och delade sidor räckte för att läsa
  data trots IOMMU [2].
- **Inga delade sidor:** en buffert upptar hela sidor. En enhet som får åtkomst till en sida ser allt
  på den, så annan data får inte ligga på samma sida.
- **Kraschad drivrutin:** enheten kan fortfarande ha I/O i gång. Kärnan stänger av enhetens
  bussmasterfunktion eller låter IOMMU-domänen blockera all åtkomst innan buffertarna går igenom steg 4–6.
- **Klartext:** buffertar som innehållit dekrypterad data (t.ex. filinnehåll eller bildbuffertar)
  nollställs innan de återanvänds eller exponeras. Det gäller även när en krypteringsdomän låses (CRYPTO.md).
- **Utan IOMMU** (eller med begränsad IOMMU, som på Pi 5) gäller inga av dessa garantier mot enheten
  själv. Det ska synas i `security`.

## Källor

1. Chromium, Memory safety, https://www.chromium.org/Home/chromium-security/memory-safety/
2. Markettos m.fl., "Thunderclap: Exploring Vulnerabilities in Operating System IOMMU Protection via DMA
   from Untrustworthy Peripherals", NDSS 2019, https://www.ndss-symposium.org/ndss-paper/thunderclap/

## Användarpekare i systemanrop (0.4 steg 3, beslut)

Kärnan läser och skriver programmets minne bara genom `AddressSpace::copy_from_user` och
`copy_to_user`: intervallet kontrolleras (inom `USER_MIN..USER_END`, ingen överflödning, högst
64 KiB), varje sida slås upp **under rymdens lås** och måste vara användarsida (och skrivbar vid
skrivning), och sedan kopieras via HHDM medan låset hålls. Saknas en sida kopieras ingenting.

Därför används **inte** `stac`/`clac` (som planerat i färdplanen): SMAP är på hela tiden och kärnan
rör aldrig en användaradress direkt, så det finns inget fönster där en felaktig pekare kan läsas,
och inget sidfel i kärnan att fånga upp. Låset hindrar en annan tråd i processen från att avmappa
(och frigöra) en sida mitt i kopieringen. Kostnaden är en sidtabellsuppslagning per sida, och att
`mem_map`/`mem_unmap` i samma process väntar under kopieringen; båda är små för de korta buffertar
systemanropen har i 0.4. Samma lås gör `mem_map` till en enhet (DOS-031, `AddressSpace::map_new`):
sidorna allokeras och nollställs före låset, och sedan görs kvotkontrollen, alla mappningar och en
eventuell återställning under **ett** grepp om låset. Två samtidiga anrop kan därför inte båda klara
kvoten, och återställningen tar bara bort de sidor som anropet själv mappade. Räknaren `pages` ökas
under låset och minskas först efter shootdown vid avmappning, så den är aldrig lägre än det verkliga
värdet medan låset hålls (kvoten kan vara för sträng ett ögonblick, aldrig för generös). Behövs stora kopior eller sidor som läses in vid behov (swap, CoW) senare
blir det `stac`/`clac` med felhantering, som ett medvetet beslut.

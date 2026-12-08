# Minneshantering och avbrott i v0.2

Det här beskriver vad som faktiskt är byggt. Målbilden finns i `ARCHITECTURE.md` avsnitt 2.

## Uppstart

1. Limine laddar kärnan på en **slumpad adress** (KASLR). Kärnan är byggd som relokerbar
   (static PIE) och `limine.conf` har `kaslr: yes`. Utan båda delarna blir det ingen KASLR.
2. Egen GDT och TSS (Limines ligger i minne som ska kunna återtas).
3. **Buddy-allokatorn** byggs från Limines minneskarta: block om 4 KiB till 4 MiB, en byte
   metadata per sida, lediga listor lagras i de lediga sidorna själva.
4. **Egna sidtabeller** byggs och laddas. Kärnan mappas sektion för sektion:
   kod = läs + kör, konstanter = bara läs, data = läs + skriv, aldrig kör.
   Allt RAM speglas (HHDM) som läs + skriv, aldrig kör, med 2 MiB-sidor där det går.
   Bildbufferten mappas write-combining (via PAT). Reserverade områden (enhetsregister,
   PCI-fönster) mappas inte i förväg, utan vid behov och okachat.
5. Kärnan byter till en **egen stack med skyddssida** och fortsätter där.
6. Heap, ACPI (MADT), APIC, timer på 100 Hz, tangentbord och seriell port via avbrott.

## Säkerhet i minnet

| Skydd | Läge | Kontrolleras av |
|---|---|---|
| W^X: ingen sida både skrivbar och körbar | `map()` vägrar, och `audit()` går igenom alla tabeller | `selftest`, `security`, `crash wx` |
| NX på all data, heap och stack | på | `crash nx` |
| WP: skrivskydd gäller även kärnan | på | `crash wx` |
| SMEP, SMAP, UMIP | på om CPU:n har dem (`-cpu max` i QEMU) | `security` |
| KASLR för kärnan, slumpad start för heap, stackar och JIT | på (RDRAND om det finns, annars TSC, som är svagt) | `security` |
| Skyddssidor under varje stack och före heapen | på. Stackspill ger dubbelfel på en egen IST-stack med tydligt besked | `crash stack` |
| Första 4 KiB (och hela nedre halvan) omappad | på | `crash null` |
| Nollställning: sidor när de lämnas ut, heap när den frigörs | på | `selftest` |

## W^X och kompatibilitet (JIT, emulatorer, Wine)

John lät mig välja policy, med villkoret att den inte ger djupa kompatibilitetsproblem senare.
Så här ser den ut:

1. **I kärnan: W^X utan undantag.** Ingen kärnkod behöver skrivbar och körbar på samma adress.
2. **JIT (emulatorer, JavaScript, WebAssembly, .NET, Javas HotSpot): dubbelmappning.** Samma fysiska
   minne mappas två gånger: en skrivbar vy och en körbar vy, på olika adresser. Det finns redan
   (`mm::jit`) och testas av `selftest`, som skriver maskinkod via den ena vyn och kör den via den
   andra. .NET (sedan version 7) använder dubbelmappning som standard. Det andra W^X-kompatibla
   sättet, att växla en sida mellan skrivbar och körbar (som Firefox gör), är också tillåtet, eftersom
   sidan aldrig är både och samtidigt. Stora JIT-motorer klarar redan det ena eller andra, eftersom
   macOS på Apple Silicon (MAP_JIT) och OpenBSD kräver det. Att få skapa JIT-minne blir en
   capability, som på macOS där en app behöver ett tillstånd för MAP_JIT.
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
- **Återta bootladdarens minne** (några MiB), **slab-cachar per CPU**, **flera kärnor**.
- **Pekarautentisering och minnestaggning** (ARM PAC/MTE) finns inte i Pi 5:s Cortex-A76.

## Avbrott

- Gamla 8259-PIC:en flyttas undan och stängs av. Local APIC och I/O APIC tar över.
- Timern kalibreras mot PIT och tickar 100 gånger per sekund (`uptime`, `sleep`).
- Tangentbord och seriell port ger avbrott. Avbrottshanteraren lägger bara bytes i en låsfri
  ringbuffert, den skriver aldrig till skärmen och allokerar aldrig minne.
- När skalet väntar på en tangent sover processorn (`hlt`). I v0.1 snurrade den på 100 %.
  Uppmätt i QEMU: ungefär 1 % av en kärna när systemet står still.

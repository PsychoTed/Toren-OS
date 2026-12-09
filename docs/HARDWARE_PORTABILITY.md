# Hårdvaruportabilitet och arkitektoniska begränsningar

Status: riktlinje, 2026-12-09. Det här är **ingen kravlista över funktioner** utan en lista över
antaganden som framtida kod **inte får bygga in**. Det mesta här ska inte byggas på länge. Poängen är
att gränssnitten som byggs nu inte stänger dörren, så att stöd för NUMA, IOMMU, heterogena kärnor eller
ARM senare kan läggas till utan omskrivningar. Det kostar inga byte i kärnan.

Färdplanen ([ROADMAP.md](ROADMAP.md)) är oförändrad. Kolumnen "När" nedan anger var i den ett område
hör hemma, inte nya steg.

## Mikrokärnan ändrar var lagren ligger

Från 0.6 kör drivrutiner i användarläge ([ARCHITECTURE.md](ARCHITECTURE.md), [CAPABILITIES.md](CAPABILITIES.md)).
Det påverkar alla lager nedan:

- **Kärnan** delar ut resurser som capabilities och håller isoleringen: minne, DMA-områden, avbrott och
  MMIO-områden, IOMMU-domäner, och ägarskapet för dem.
- **Drivrutinens körtidsbibliotek** (i användarläge) gör det bekväma: cacheunderhåll, barriärer,
  kölogik, val av avbrottsaffinitet.
- **Hårdvarubeskrivningen** (vad som finns, var och hur det hänger ihop) normaliseras en gång, och varken
  schemaläggare, minnesallokator eller drivrutiner tolkar ACPI- eller Device Tree-tabeller själva.

## Antaganden som inte får byggas in

| # | Antagande som inte får byggas in | Läget i dag | Riktning för gränssnittet | När |
|---|---|---|---|---|
| 1 | Alla kärnor är lika snabba och har samma cache | `CpuInfo` med kapacitet 1024 och okänd topologi (`None`) | Se [ARCHITECTURE.md](ARCHITECTURE.md), "Kärnor: identitet, topologi och plan" | Topologi efter stabil SMP, viktad schemaläggning senare |
| 2 | Allt RAM kostar lika mycket att nå | En buddy-allokator, `frame::alloc_block(order)` | `alloc_pages(order, policy)` med policy `Any`, `Local`, `PreferredNode(id)`, `StrictNode(id)` | Gränssnittet tidigt, flera noder vid behov |
| 3 | En NUMA-nod är en processorsockel | Ingen NUMA | Noder kommer från SRAT (ACPI) eller Device Tree och kan vara flera per sockel | Med 2 |
| 4 | Alla enheter har koherent DMA | Ingen DMA | DMA-gränssnitt med riktning och ägare, cacheunderhåll i körtidsbiblioteket | Före första DMA-drivrutinen (0.6–0.7) |
| 5 | Fysisk adress = DMA-adress | Ingen DMA | Tre adresstyper som inte får blandas ihop: virtuell, fysisk, DMA-adress (IOVA) | Före första DMA-drivrutinen |
| 6 | Alla externa avbrott går till CPU 0 | Tangentbord och COM1 går till BSP via IOAPIC | Generiskt avbrottslager med allokering, affinitet, maskering; MSI/MSI-X | Affinitet tidigt, MSI-X med PCIe |
| 7 | Alla kärnor måste ha periodiska timeravbrott | LAPIC-timer 100 Hz på varje kärna, BSP räknar tiden | Uppdelning ClockSource / ClockEvent / schemaläggare; tickless senare | Uppdelningen relativt tidigt, tickless senare |
| 8 | TSC är synkron mellan kärnor för att den är invariant | TSC används bara till slumpfrö | Klockkällan kontrolleras per kärna innan den litas på | Med 7 |
| 9 | All hårdvaruinformation kommer från ACPI | ACPI (MADT, DMAR/IVRS) läses direkt i `acpi.rs` | Normaliserad hårdvarubeskrivning från ACPI, Device Tree och CPUID | Stegvis, senast med aarch64 (0.11) |
| 10 | x86_64 betyder UEFI | BIOS och UEFI testas båda (Limine) | Inget i kärnan får kräva UEFI-tjänster | Gäller redan |
| 11 | Alla processorer har x86:s minnesmodell | Princip i [ARCHITECTURE.md](ARCHITECTURE.md), "Minnesmodellen" | Synkronisering enligt Rusts minnesmodell | Gäller redan |
| 12 | Schemaläggaren vet hur en kärna sover eller byter frekvens | `sti; hlt` i tomgång | Separat mekanism för viloläge och frekvens; högsta frekvens är inte alltid högsta prestanda | Betydligt senare |

## 1–3. Minne och NUMA

En enda buddy-allokator räcker tills en verklig maskin behöver mer. Men den som allokerar ska säga
**vad den vill ha**, inte **var det ligger**:

```text
alloc_pages(order, policy)
policy: Any | Local | PreferredNode(id) | StrictNode(id)
```

I dag finns bara nod 0 och policyn är alltid `Any`. Lokalitet, avstånd och prestanda läses senare ur
ACPI SRAT, SLIT och eventuellt HMAT, eller ur Device Tree. Det här är ett specialfall av
minnespoolerna med egenskaper i [MEMORY.md](MEMORY.md) ("Minnespooler med egenskaper"), där NUMA-nod
och åtkomstkostnad redan finns med.

## 4–5. DMA, cachekoherens och adresser

Fel här ger **tyst datakorruption**, därför ska gränssnittet finnas före den första DMA-drivrutinen.

| Adress | Används av |
|---|---|
| Virtuell adress | CPU:n och kod (kärna eller process) |
| Fysisk adress | RAM och minnesallokatorn |
| DMA-adress (IOVA) | Enheten, via IOMMU om den finns |

De kan ha samma siffervärde (utan IOMMU, på x86 med koherent DMA), men koden får aldrig utgå från det.
En drivrutin får alltid en DMA-adress ur DMA-gränssnittet och skickar aldrig en fysisk adress till en
enhet.

Ansvaret delas:

| Del | Var | Ansvar |
|---|---|---|
| Ägarskap och livslängd | kärnan | En ägande capability per buffert, livscykeln i [MEMORY.md](MEMORY.md) ("DMA-buffertar: ägande och livscykel") |
| IOMMU-mappning | kärnan | Bufferten mappas bara i drivrutinens domän, med minsta rättighet |
| Allokering | kärnan | Hela sidor ur en pool med rätt DMA-adresserbarhet, nollställda |
| Cacheunderhåll | körtidsbiblioteket | Efter riktning (till enheten, från enheten, båda) och enhetens koherens. Ingen enskild instruktion (t.ex. ARM:s `DC CIVAC`) är rätt i alla lägen |
| Minnesbarriärer | körtidsbiblioteket | Även koherent DMA behöver barriärer, t.ex. mellan att skriva en deskriptor och att signalera enheten |
| Ägarbyte CPU ↔ enhet | körtidsbiblioteket | `till_enhet` och `från_enhet` markerar vem som äger bufferten just nu; CPU:n rör den inte medan enheten äger den |

Drivrutinen behöver aldrig veta vilka cacheinstruktioner processorn har.

## IOMMU

IOMMU (Intel VT-d, AMD-Vi, ARM SMMU) är det som hindrar en enhet från att gå förbi W^X, skyddssidorna
och minnesägarskapet. Utan den kan en PCIe-enhet läsa och skriva allt minne. Den byggs i 0.6 (QEMU
`intel-iommu`), men DMA-gränssnittet ska kunna använda den från början, och utan IOMMU ska det synas i
`security` (se [MEMORY.md](MEMORY.md)).

### När en drivrutin kraschar

Det räcker **inte** att avsluta drivrutinsprocessen: enheten kan ha DMA och avbrott i gång mot buffertar
som drivrutinen ägde, och de buffertarna får inte hamna hos någon annan medan enheten fortfarande kan nå
dem. Kärnan gör därför, i den här ordningen:

1. **Återkalla** alla drivrutinens capabilities (MMIO, avbrott, DMA-områden, IOMMU-domän) i
   härledningsträdet ([CAPABILITIES.md](CAPABILITIES.md), "Återkallelse"). Inga nya åtkomster därefter.
2. **Tysta enheten:** stäng av bussmaster-biten i PCI-konfigurationen och maskera enhetens avbrott
   (MSI/MSI-X och INTx). Gör en funktionsåterställning (FLR) där enheten stöder den.
3. **Stäng IOMMU-domänen:** låt den blockera all åtkomst, ta bort mappningarna och töm IOTLB (och
   enhetens egna översättningscacher vid ATS). **Vänta tills tömningen är bekräftad.**
4. **Först nu** går buffertarna igenom nollställning och återlämning (steg 5–6 i livscykeln i
   [MEMORY.md](MEMORY.md)).

**Utan IOMMU** kan kärnan inte veta att enheten har slutat: steg 2 är det enda skyddet, och en enhet
som inte respekterar bussmaster-biten eller saknar FLR kan fortsätta skriva. Buffertar som en kraschad
DMA-kapabel drivrutin ägde sätts då i **karantän**: de lämnas aldrig ut till någon annan förrän enheten
bevisligen återställts (FLR, eller omstart av maskinen). Hellre förlorat minne än minne som en enhet
skriver i hos en ny ägare. Det syns i `security`.

En ny instans av drivrutinen får en ny IOMMU-domän och nya buffertar, aldrig den kraschade instansens.

IOMMU räcker inte ensamt för säker isolering eller vidarekoppling av enheter till gäster: avbrott
(interrupt remapping), enhetsgrupper (enheter som inte kan skiljas åt) och PCIe-topologin spelar också
roll.

## 6. Avbrott och MSI-X

```text
Drivrutin
  → generiskt avbrottslager: allokering, CPU-affinitet, maskering, hanterare
      → x86: APIC, IOAPIC, MSI/MSI-X
      → ARM: GIC, ITS
```

Ett avbrott är en capability som kärnan delar ut. Drivrutinen anger önskad affinitet men vet inget om
APIC- eller GIC-register. Att tangentbord och seriell port går till BSP i dag är en förenkling, inget
krav. Avbrottsköer per kärna minskar låskonkurrensen i drivrutiner men tar inte bort all
synkronisering.

## 7–8. Tid och tickless

| Del | Ansvar |
|---|---|
| ClockSource | Läsa monoton tid (x86: TSC, HPET; ARM: Generic Counter) |
| ClockEvent | Ge ett avbrott vid en viss tidpunkt (LAPIC-timer, TSC-deadline, ARM Generic Timer) |
| Schemaläggare | Bestämma när nästa händelse behövs |

Då kan klockkällan bytas utan att schemaläggaren skrivs om. **Invariant TSC** betyder att frekvensen
är konstant, inte att alla kärnors räknare är synkrona: det måste kontrolleras (Linux gör det i
`tsc_sync.c`, med `TSC_ADJUST` där det finns).

**Tickless:** med 100 Hz och 16 kärnor blir det 1 600 timeravbrott per sekund även när inget händer.
Tickless tomgång tar bort de flesta. Den fungerande SMP-timern ändras inte nu; stabiliteten går före,
särskilt efter `sti; ret`-felet.

## 9–10. Hårdvarubeskrivning

```text
ACPI      Device Tree      CPUID
   └─────────┼──────────────┘
             ▼
     hårdvaruupptäckt
             ▼
   normaliserad beskrivning
   ┌─────────┼──────────┐
  CPU      minne     enheter
   ▼         ▼          ▼
schemal.  allokator  drivrutiner
```

Schemaläggaren tolkar inte PPTT, allokatorn tolkar inte SRAT, och en drivrutin vet inte om dess
MMIO-adress kom från ACPI eller Device Tree. Den får ett MMIO-område som capability.

**AML:** en del ACPI-funktioner (strömhantering, vissa enheter) kräver att AML-bytekod tolkas. Vi skriver
ingen egen tolk. Behövs en utvärderas en etablerad: **uACPI** (MIT-licens) eller **ACPICA** (Intels
BSD-variant eller GPLv2: vi skulle använda BSD-varianten, ingen GPL-kod tas in). En AML-tolk är stor
och kör firmwarekod, så den hör hemma i en isolerad tjänst i användarläge, inte i kärnan. Den når
hårdvaran bara via capabilities som kärnan delat ut (de I/O-portar, MMIO-områden och PCI-
konfigurationsfönster som ACPI-tabellerna beskriver), så en bugg i tolken eller i firmwarens AML kan
inte nå annat minne. Det håller också kärnan liten.

## 11. Minnesmodellen

Gäller redan och står i [ARCHITECTURE.md](ARCHITECTURE.md): gemensam kod förutsätter aldrig x86 TSO,
och `unsafe` är ingen genväg runt synkroniseringen.

## 12. Strömhantering

| Funktion | När |
|---|---|
| Enkel tomgång (`hlt`, `wfi`) | finns (`sti; hlt`) |
| Tickless tomgång | medel |
| Frekvensreglering | senare |
| Djupa C-tillstånd | senare |
| Energimedveten schemaläggning | långsiktigt |
| Viloläge och återupptagning | långsiktigt |
| Ta kärnor i och ur drift under körning | långsiktigt |

Schemaläggaren ska inte veta hur en kärna somnar eller byter frekvens. Det sköts av en separat
mekanism som schemaläggaren frågar, och högsta frekvens är inte alltid snabbast (värme, delad budget
mellan kärnor).

## Källor

- uACPI, https://github.com/uACPI/uACPI
- ACPICA-licens, https://intel.com/content/www/us/en/developer/articles/license/acpica-licensing.html
- Linux `arch/x86/kernel/tsc_sync.c`, https://sources.debian.org/src/linux/6.1.8-1/arch/x86/kernel/tsc_sync.c

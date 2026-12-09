# Säkerhetsmodell: garantier och deras gränser

Det här dokumentet handlar inte om *vilka tekniker* vi använder, utan om *vilka garantier* systemet ska
ge. Varje invariant har ett ID. Varje implementation måste uppfylla dem, och varje invariant ska ha
automatiska tester (se [TESTING.md](TESTING.md)). Hotbilden står i [THREAT_MODEL.md](THREAT_MODEL.md).

**Status v0.2:** ingen av invarianterna I1–I9 gäller ännu, eftersom allt kör i ring 0. Bara
kärnans egna minnesskydd (K-invarianterna) gäller delvis.

## Ingen säkerhetsmarknadsföring

Disruption OS lovar inte mer än det kan hålla. Varje påstående i dokumentationen ska ange sina
förutsättningar. Formuleringar som "kan inte", "alltid" och "på riktigt" används bara när
förutsättningarna står bredvid.

## Invarianter för capabilities och processer

| ID | Invariant |
|---|---|
| I1 | En process får aldrig åtkomst till ett objekt utan en giltig capability till objektet. |
| I2 | En process kan inte utöka sina egna rättigheter. Det enda sättet att få nya är att någon som har dem ger dem. |
| I3 | Delegering ger aldrig mottagaren större rättigheter än avsändaren har (bara lika eller färre). |
| I4 | En capability som markerats som ej överlåtbar kan inte överlåtas, varken direkt eller via en mellanhand. |
| I5 | När en capability återkallas förlorar alla capabilities som härletts ur den sin verkan, innan återkallelseanropet returnerar. |
| I6 | En process kan inte läsa eller skriva en annan process minne utan en uttrycklig capability till delat minne. |
| I7 | En drivrutin kan inte läsa eller skriva minne utanför sina tilldelade områden, varken via CPU:n eller via DMA (förutsätter IOMMU, se nedan). |
| I8 | Felaktiga systemanrop och IPC-meddelanden kan inte krascha kärnan. De ger en felkod. |
| I9 | Inget program får mer rättigheter bara för att användaren som startade det har dem (ingen omgivande behörighet). |

## Invarianter för kärnan

| ID | Invariant | Status v0.2 |
|---|---|---|
| K1 | Ingen sida är samtidigt skrivbar och körbar i kärnans adressrymd (virtuell W^X), och ingen körbar fysisk sida i kärnan är skrivbar via något alias, t.ex. HHDM (fysisk W^X, ADR-0015). | ✅ kontrolleras av `audit()` och `selftest` (fysisk W^X sedan rättelsen efter 0.2) |
| K2 | Inga laddbara moduler i ring 0. All kod i ring 0 är del av den signerade kärnbilden. | ✅ (det finns ingen modulladdare) |
| K3 | Minne nollställs innan det lämnas ut till en ny ägare. | ✅ för sidor och heap |
| K4 | Kärnan läser eller kör aldrig användarminne av misstag (SMEP/SMAP på x86, PAN/PXN på ARM). | delvis: på om CPU:n stöder det |
| K5 | `unsafe` finns bara i moduler som är listade och granskade (se TESTING.md). | plan |

## Invarianter för data

| ID | Invariant |
|---|---|
| D1 | Användardata i vila är krypterad med autentiserad kryptering. Manipulerade block upptäcks vid läsning. |
| D2 | Ett (nyckel, nonce)-par krypterar aldrig två olika klartexter, även efter återställning av ögonblicksbilder, kloning eller återställning av hela diskavbilden. Se [DFS.md](DFS.md). |
| D3 | Med återställningsnyckeln kan data läsas utan Disruption OS (`dfs-recovery`, öppet format). |
| D4 | Ögonblicksbilder kan bara tas bort via en capability som vanliga program aldrig får. |
| D5 | När låsningen av en volym i låsklass L2–L4 är klar finns varken volymnyckeln, huvudnyckeln eller volymens sidor i filsystemets cache kvar i RAM ([ADR-0018](adr/0018-lasklasser.md)). |
| D6 | Det finns ingen väg till en användares data utom de nyckelplatser användaren själv har skapat och kan se ([ADR-0017](adr/0017-inga-bakdorrar.md)). |

## Löften och deras förutsättningar

Den första versionen av arkitekturdokumenten var för kategorisk på flera ställen. Här är rättelserna.

| Tidigare formulering | Vad som faktiskt gäller | Förutsättningar och undantag |
|---|---|---|
| "Intrång överlever inte omstart" | Skadlig kod kan inte ligga kvar i **systemvolymen** efter omstart, eftersom den verifieras. | Skadlig kod kan finnas kvar i skrivbar användardata, konfiguration, autostart-inställningar eller i firmware. |
| "Man kan alltid rulla tillbaka" | Man kan rulla tillbaka till en ögonblicksbild som finns kvar och är intakt. | Förutsätter att disken fungerar, att ögonblicksbilderna inte raderats av någon med rätt att radera dem, och att angriparen inte haft System Owner-rättigheter. Ögonblicksbilder är inte backup. |
| "CoW ger alltid ett konsistent tillstånd" | Efter ett strömavbrott är filsystemet i ett tidigare bekräftat tillstånd. | Förutsätter korrekt skrivordning, att `flush`/FUA respekteras av disken, och fungerande hårdvara. Diskar som ljuger om flush kan förstöra vilket filsystem som helst. |
| "En kapad firmware ger fel TPM-mätning" | Ändringar i de delar som mäts *efter* mätkedjans rot ger fel mätning. | Om roten för mätningen (t.ex. firmwarens tidigaste del eller Boot Guard) är komprometterad kan mätningarna förfalskas. |
| "Att förstöra volymnyckeln raderar volymen på riktigt" | Data blir oläsbar för den som saknar en kopia av nyckeln. | Förutsätter att inga kopior av nyckeln finns kvar: inte i gamla nyckelpaket, backuper, minnesdumpar eller hos en angripare som redan läst den. |
| "Kraschar en drivrutin lever maskinen vidare" | Kärnan och orelaterade program lever vidare. | Den funktion drivrutinen gav kan vara borta. Kraschar diskdrivrutinen kan osparad data gå förlorad. |
| "Din data är din även efter intrång" | Integritet och tillgänglighet kan återställas från ögonblicksbilder. | **Sekretess kan inte återställas.** Kod som kör som användaren medan volymen är upplåst kan läsa det användaren kan läsa. Capabilities och separat låsta volymer begränsar hur mycket. |
| "Låst skärm = datan är kryptografiskt låst" | Gäller volymer i L2–L4 efter att låsningen är klar (D5). | Data som ett program redan har läst finns kvar i programmets minne om programmet bara fryses. L1-volymer är fortfarande upplåsta. Skydd mot DMA kräver IOMMU, skydd mot kylda minnen kräver minneskryptering. |
| "Drivrutiner kan inte äga maskinen" | En drivrutin i användarläge kan inte komma åt minne utanför sina capabilities (I7). | Gäller bara fullt ut med IOMMU. Pi 5 har begränsat IOMMU-stöd. Hårdvarubuggar i själva enheten är utanför modellen. |

## Vad modellen inte omfattar

- Sidokanaler i CPU:n (Spectre m.fl.). Kända motåtgärder används, men ingen garanti ges.
- Fysiska labbangrepp (kylning av minne, avlyssning av bussar, felinjicering).
- Firmware och stängd firmware i enheter.
- Användare som frivilligt ger bort sin återställningsnyckel eller godkänner skadliga program.

## Öppna frågor

- Hur formaliseras I5 (återkallelse) när en capability finns i ett IPC-meddelande som ännu inte
  levererats? Förslag i [CAPABILITIES.md](CAPABILITIES.md).
- Ska invarianterna modelleras formellt (TLA+ eller Lean) för capability-systemet? Värt att prova i
  liten skala när 0.5 designas.

# Design: varför Disruption OS ser ut som det gör

Det här dokumentet beskriver **varför**. Hur det byggs står i [ARCHITECTURE.md](ARCHITECTURE.md)
och detaljdokumenten. Ordningen står i [ROADMAP.md](ROADMAP.md). Enskilda beslut med alternativ och
nackdelar finns i [adr/](adr/).

Disruption OS försöker inte vara ett nytt Linux eller Windows. Det är ett försök att svara på frågan:
hur skulle ett operativsystem se ut om man började från noll i dag, med dagens kunskap om säkerhet,
hårdvara och användarens rättigheter, utan fyrtio års bakåtkompatibilitet som styr kärnan?

Det finns inget slutdatum och inget löfte om version 1.0. Varje fungerande milstolpe är en
prestation i sig.

## Principer (projektets konstitution)

Varje arkitekturbeslut ska kunna motiveras utifrån en eller flera av dessa. Ett förslag som bryter mot
en princip kräver en ADR som förklarar varför.

1. **Din data är din.** Användaren håller nyckeln, inte tillverkaren och inte systemet. Data ska gå att
   läsa även om Disruption OS slutar utvecklas (öppet dokumenterat format, fristående
   återställningsverktyg).
2. **Alltid återställbart, så långt det går.** Systemet ska kunna rullas tillbaka till ett känt läge.
   Gränserna för det löftet står uttryckligen i [SECURITY_MODEL.md](SECURITY_MODEL.md).
3. **Minsta möjliga privilegium.** Ingen kod får mer åtkomst än den uttryckligen fått, och inget
   program får mer bara för att användaren som startade det har mer.
4. **Liten kärna.** Det som inte måste ligga i ring 0 ska inte göra det. Inga laddbara moduler i ring 0.
5. **Användaren har kontrollen.** Systemet arbetar på användarens uppdrag, inte tillverkarens. Ägaren
   kan byta signeringsnycklar, välja uppdateringskällor och installera egna systembyggen.
6. **Transparens som standard.** Systemet ska kunna förklara vad det gör, varför och på vems begäran:
   vilka rättigheter ett program har (`cap list`), vilka skydd som är aktiva (`security`), vilken
   kryptografi som används (`crypto status`).
7. **Fel isoleras, de sprids inte.** En komponent som slutar fungera ska påverka så liten del av
   systemet som möjligt. Kraschar ljudet förlorar du ljudet, inte datorn eller dokumentet.
8. **Inga bakdörrar, ingen försvagning.** Systemet byggs för användarens rätt till privatliv och till
   sin egen data. Ingen huvudnyckel, ingen nyckeldeposition, ingen dold väg in, och inget skydd
   försvagas för att det kan missbrukas ([ADR-0017](adr/0017-inga-bakdorrar.md)).

Och en arbetsregel som följer av dem: **verifiera fundamentet innan nästa funktion byggs ovanpå.**
Rust ger ett försprång, inte ett bevis. Se [TESTING.md](TESTING.md).

## Huvudidéerna i korthet

### Capabilities i stället för root

- Processer får **ingenting** som standard. All åtkomst (filer, nätverk, enheter, andra processer) ges
  som capabilities: oförfalskbara handtag som kärnan håller reda på. Systemanrop tar handtag, inte
  sökvägar. Detaljer: [CAPABILITIES.md](CAPABILITIES.md).
- Frågan är inte "vad får den här användaren göra?" utan "vad behöver just den här processen för sin
  uppgift?". En bildredigerare får den bild du öppnar, inte hela hemkatalogen.
- **Filväljaren är behörigheten** (powerbox): att välja en fil i systemets dialog *är* att ge
  programmet rätt till den.
- **Ingen allsmäktig root**, men tydligt ägarskap: *User*, *Administrator* (tillfälliga, specifika
  capabilities) och *System Owner* (äger förtroenderoten och säkerhetspolicyn). Ägande och
  körrättigheter är två olika saker. Se [IDENTITY.md](IDENTITY.md). `whoami` = `root` i 0.x är en
  platshållare.

### Mikrokärna och isolerade drivrutiner

- Kärnan sköter bara minne, schemaläggning, IPC, capabilities och avbrottsroutning. Drivrutiner,
  filsystem, nätverk och grafik kör i användarläge.
- Användarläge gör inte i sig en drivrutin säker: DMA, MMIO, avbrott och delat minne måste också
  begränsas (IOMMU). Se [SECURITY_MODEL.md](SECURITY_MODEL.md).

### Lagring

- Copy-on-write med ögonblicksbilder, pooler och volymer i stället för fasta partitioner, autentiserad
  kryptering. Eget filsystem (DFS) som **utvecklas som ett separat bibliotek och testas på Linux** innan
  det kommer in i systemet. Se [DFS.md](DFS.md).
- **Återställning ska vara oberoende av Disruption OS:** formatet och nyckelhierarkin dokumenteras
  öppet, och `dfs-recovery` ska kunna läsa en volym på Linux, Windows och macOS med
  återställningsnyckeln.

### Kryptering och nycklar

- **En nyckelhierarki:** en slumpad huvudnyckel skyddas av två oberoende inpackningar, en från
  lösenordet (Argon2id) och en från återställningsnyckeln (24 ord). Huvudnyckeln packar in
  volymnycklarna. Byta lösenord = packa om en nyckel, inte kryptera om disken. Se [CRYPTO.md](CRYPTO.md).
- Vid installation måste användaren spara återställningsnyckeln (papper eller USB) och bekräfta den
  innan något krypteras. En förlorad nyckel är förlorad data, och det sägs rakt ut.
- Kvantsäker kryptografi från första signaturen, och krypto-agilitet som krav. CNSA 2.0 är referens,
  inte dogm.

### Skal och skript

- **Skalets kommandospråk** (`ls`, `dir`, `copy`, `mem`) och **skriptspråket** är två olika saker.
- Skriptspråk: **Rhai** (Rust, sandlådat: skript kan bara det värdprogrammet exponerar). Reserv: Lua.
  Inte Python (stort, svårt att sandlåda, kräver mycket av OS:et).
- **Rhai kör aldrig i ring 0.** Skript kör som egna processer med egna capabilities och resursgränser:
  max tid, max minne, max rekursion, och fil- och nätverksåtkomst bara via uttryckliga capabilities.
- **Strukturerad utdata tidigt:** kommandon får `--json` (och `--raw` där det passar) så att skript och
  framtida grafiska verktyg aldrig behöver tolka text som är skriven för människor.

### Program och kompatibilitet

- Linux-kompatibilitet är ett **separat delsystem** bredvid det egna API:et, inte något som styr kärnan.
  Linuxprogram får inga särskilda privilegier. Första målet: ett litet statiskt länkat Linuxprogram
  som kör utan att veta om att det kör på Disruption OS. Wine långt senare.
  Se [COMPATIBILITY.md](COMPATIBILITY.md).
- Emulatorer (öppen källkod) körs sandlådade och kopplas till filtyper.

## Språk och region (i18n)

Bestämt i 0.1.1 och justerat efter granskningen i december 2026:

- **Ingen hårdkodad text.** Allt användaren ser går via meddelande-ID. I dag ligger tabellen i
  `kernel/src/i18n.rs`, eftersom skalet fortfarande kör i kärnan.
- **Kärnan ska på sikt bara skicka strukturerade händelser och felkoder**, inte färdig text:
  `MEMORY_ALLOCATION_FAILED requested=4096 available=1024 pid=1042`. Översättningen görs i
  användarläge (skalet, en systemtjänst eller det grafiska gränssnittet). När skalet flyttar ut ur
  kärnan (v0.5) flyttar översättningstabellerna med. **Fluent hamnar i användarläge, aldrig i
  kärnan.** Kärnan behåller bara en minimal uppsättning texter för panikskärm och tidig boot, då inga
  tjänster finns. Händelsekoderna definieras i [ABI.md](ABI.md).
- **Engelska är källspråk och reservspråk.** Svenska är en översättning bland andra.
- **Översätts aldrig:** kommandonamn, flaggor, filnamn, felkoder, händelse-ID:n och tekniska namn
  (t.ex. `#PF Page fault`). Skript ska fungera likadant oavsett språk och aldrig tolka översatt
  utskrift (därför `--json`).
- **Fyra separata inställningar:** språk, tangentbordslayout, tidszon och format (datum, tal). I dag
  sätts språk och tangentbord på bootraden (`lang=sv keymap=se`). Senare skriver installationen en
  konfigurationsfil.
- **Datum** i ISO 8601 (`2026-12-08 18:49:00`) tills formatinställningar finns.
- **Plural och grammatik** sköts av Fluent i användarläge.
- **UTF-8 överallt.** Konsolen ritar i dag ASCII + Latin-1. Kyrilliska och grekiska är enkelt.
  Kinesiska, japanska och koreanska kräver dubbelbreda tecken. Arabiska och hebreiska hör hemma i ett
  grafiskt gränssnitt med en riktig textformare (t.ex. rustybuzz).
- **Filnamn är en egenskap hos volymen**, inte en global regel. Standard för hemvolymen: bevara
  skiftläge, jämför skiftlägesokänsligt med Unicodes standardregler (språkoberoende, så turkiskans
  i/İ inte ger olika resultat på olika maskiner), normalisera till NFC. Volymer för
  Linux-kompatibilitet och utveckling kan vara skiftlägeskänsliga. Volymen lagrar vilken
  Unicode-version och vilka regler den använder, så att en systemuppdatering aldrig ändrar vilka
  befintliga filnamn som räknas som samma. Se [DFS.md](DFS.md).

## Arkitekturer

- x86_64 i QEMU är huvudplattformen tills mikrokärnan är stabil. aarch64 hålls kompilerbar hela tiden
  (`make check-arm` ingår i testerna), sedan QEMU `virt`, sedan Raspberry Pi 5.
- Allt CPU-specifikt bakom `kernel/src/arch/`. Ny arkitektur = ny mapp med samma funktioner.

## Färdplan

Det finns en enda färdplan: [ROADMAP.md](ROADMAP.md).

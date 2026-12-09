# ADR-0020: Ytkontraktet: ägarskap, buffertars livscykel, kompositörens budget och återhämtning

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Kompletterar:** [ADR-0019](0019-gui-i-anvandarlage.md) (ersätter den inte)
- **Datum:** 2026-12-09

## Sammanhang

ADR-0019 lade GUI:t i användarläge och låste kontraktet mellan program och kompositör på
begreppsnivå. En extern granskning (2026-12-09) godtog arkitekturen och färdplanen men pekade ut fyra
delar som var för oprecisa för att bygga verktygslådan mot, och som är dyra att upptäcka sent:

1. Läsrätt hos kompositören gör inte bufferten oföränderlig. Programmet kan fortfarande skriva i den,
   och löftet "bara trasiga bilder i det egna fönstret" måste hålla i hela kedjan, även vid direkt
   scanout.
2. Det var inte sagt när en buffert släpps om bilden aldrig visas.
3. Kompositörens egna resurser per klient hade ingen gräns, och `WOULD_BLOCK` sa inte vad klienten ska
   vänta på.
4. Återhämtningen efter en krasch i kompositören saknade en namngiven ägare.

Det här är preciseringar, inte ett nytt beslut i sak. ADR-0019 gäller oförändrad. Där den här ADR:en är
mer precis går den före. Färdplanen ändras inte.

Allt nedan är krav på designen. Inget av det är byggt.

## Beslut

### 1. Ägarskap: klienten äger pixelvärdena, kompositören allt annat

- **Programmet äger pixelvärdena** i sina buffertar, och bara dem.
- **Kompositören äger geometri, klippning, stapling och betrodda överlägg** (systemdialoger, indikatorn
  för pågående skärmdelning, markeringen för betrodda ytor). Inget en klient skriver i sin buffert kan
  ändra var den visas, hur stor den är eller vad som ligger ovanpå.
- **Det gäller varje presentationsväg**, även framtida direkt scanout och hårdvaruplan. En klientbuffert
  på ett eget plan får aldrig hamna ovanför en betrodd yta eller indikator. Kan kompositören inte
  garantera det med hårdvaran, lämnar den direkt scanout för den ytan och sammanfogar själv så länge
  den betrodda ytan visas.
- **Samtidiga skrivningar i Rust.** Delat buffertminne kan ändras av programmet medan kompositören läser
  det. Kompositören får därför **aldrig** skapa en vanlig referens (`&[u8]`, `&[T]`, `&T`) till delat
  minne, eftersom Rust då antar att minnet inte ändras och beteendet blir odefinierat. Läsning sker bara
  via en liten, granskad modul med råpekare och volatila eller atomära läsningar, eller genom att
  kopiera till kompositörens eget minne. Modulen ska ha `// SAFETY:`-kommentarer och listas i
  `docs/UNSAFE.md` när den finns. Samma regel gäller verktygslådans Disruption-backend och alla andra
  som läser minne som en annan process kan skriva i.
- Första versionen får välja den enklaste säkra vägen, t.ex. att kopiera skadade områden till
  kompositörens eget minne när en commit tas i bruk. Då kan bufferten släppas tidigt. GPU-vägen ska
  senare bevara samma garantier.

### 2. Buffertens livscykel: `presented`, `discarded` och `release`

Tre olika besked som inte får blandas ihop:

| Besked | Betyder | Till vad |
|---|---|---|
| `presented` | Bilden från en commit **visades faktiskt**, med monoton tidsstämpel | Bildtakt och mätning |
| `discarded` | Bilden från en commit **kommer aldrig att visas** (ersatt, ytan dold, tidsgräns, ytan förstörd) | Bildtakt och mätning |
| `release` | Kompositören **och visningsdrivrutinen** är färdiga med bufferten. Programmet får skriva i den igen | Återanvändning av buffertar |

Varje commit får exakt ett av `presented` och `discarded`. **Varje accepterad buffert får exakt ett
`release`**, i alla fall:

| Fall | När `release` kommer |
|---|---|
| Visad och sedan ersatt | När den nya bilden tagits i bruk och ingen längre läser den gamla |
| Ersatt av en senare commit innan den visades | Direkt när den ersatts (`discarded`), om ingen läser den |
| Acquire-punkten signaleras aldrig | Ytan fortsätter visa sitt förra innehåll. När en senare commit ersätter den, eller ytan förstörs, kommer `discarded` och `release` (kompositören har aldrig läst den) |
| Ytan är dold | Kompositören får behålla den senast gällande bufferten för att kunna rita ytan igen (t.ex. i översikten). `release` kommer när en ny buffert ersätter den eller ytan förstörs |
| Direkt scanout | Först när skärmen **slutat läsa** bufferten, alltså efter nästa bildbyte, inte när kompositören är klar |
| Ytan förstörs | För alla dess buffertar, när visningsdrivrutinen slutat läsa dem |
| Klienten kopplas bort eller dör | Inget skickas. Kompositören släpper sina mappningar när visningsdrivrutinen slutat läsa |
| Kompositören dör | Klienten får `PEER_DEAD` och får då betrakta alla sina buffertar som släppta. Återtagandet i avsnitt 4 ser till att visningsdrivrutinen slutat visa dem |

**Bildloopen väntar aldrig på en enskild klient.** En commit vars acquire-punkt inte signalerats tas
helt enkelt inte i bruk i den här bilden. Kompositören fortsätter rita övriga ytor och leverera
inmatning. En klient som aldrig blir klar håller bara upp sin egen yta. Kompositören får efter en
tidsgräns kassera en hängande commit (`discarded` + `release`) och markera klienten som "svarar inte".

### 3. Kompositörens budget per klient och `WOULD_BLOCK`

Taket på obehandlade commits per yta (ADR-0019, förslag 2) begränsar en kö. Det räcker inte, eftersom
en klient kan ha många ytor och eftersom vissa resurser lever längre än en köpost. Därför:

- **Budget per klient för kompositörens egna resurser:** antal ytor, antal registrerade buffertar,
  mappade bytes i kompositörens adressrymd, väntobjekt (acquire- och release-punkter), köposter och
  obehandlade commits **sammanlagt** över alla ytor. Den som startar programmet kan sätta gränserna,
  annars gäller förvalda värden.
- Programmets egen minnesbudget (ADR-0019 G8) täcker pixlarna. Kompositörens budget täcker det
  kompositören själv måste hålla för klientens räkning. Båda behövs.
- En klient över sin budget får ett fel, aldrig kompositören slut på minne. Andra klienter påverkas inte.
- **`WOULD_BLOCK` anger alltid vad som väcker klienten.** Svaret säger vilket villkor som blockerar (kön
  för en viss yta, eller klientens budget) och därmed vilken händelse klienten ska vänta på: nästa
  `release`, `presented` eller `discarded` för den ytan, eller för någon av klientens ytor vid
  budgetgränsen. Händelsen kommer alltid, eftersom varje commit till slut tas i bruk eller kasseras
  (avsnitt 2). Klienten väntar med samma väntanrop som för allt annat (ADR-0017 krav 7) och behöver
  aldrig polla.

### 4. Återhämtning: övervakaren och visningsdrivrutinen äger vägen tillbaka

- **Övervakaren** (supervisor, [IPC.md](../IPC.md)) håller de ursprungliga capabilities för skärmen
  och den råa inmatningen. Kompositören får bara härledda kopior.
- När kompositören dör **återkallar övervakaren** de härledda capabilities
  ([CAPABILITIES.md](../CAPABILITIES.md), återkallelse). Då gäller:
  - **Visningsdrivrutinen** slutar visa klientbuffertar och visar en egen återställningsvy som den ritar
    själv, utan kompositören.
  - **Rå inmatning** går tillbaka till övervakaren (eller en återställningskonsol som den startar), så
    att användaren har tangentbord och mus.
  - **Skärmdelning och skärminspelning avslutas:** deras capabilities är härledda från kompositörens och
    återkallas med dem. De startar aldrig om automatiskt; användaren får ge dem på nytt.
  - **Pekarlås och fångad pekare upphör.** De finns bara som tillstånd i kompositören, och
    inmatningsdrivrutinen har inget eget låst läge.
- Sedan startar övervakaren en ny kompositör, ger den skärm och inmatning, och **delar ut nya
  anslutnings-capabilities** till de program som överlevde, via den kanal övervakaren redan har till
  dem (den som startade dem). Det finns ingen global namnrymd att leta upp kompositören i (ADR-0019).
  Program som inte stöder återanslutning avslutas eller fortsätter utan fönster; det påverkar inte
  återtagandet.
- Detta preciserar ADR-0019:s krav på att användaren alltid ska ha en väg tillbaka: ägaren är
  övervakaren tillsammans med visningsdrivrutinen, inte kärnan.

**QEMU-acceptanstest** (läggs till när kompositören finns, och ska vara grönt innan GUI:t räknas som
fungerande):

| Testfall | Steg | Krav för godkänt |
|---|---|---|
| `compositor-kill-pointer-lock` | Starta kompositör och ett testprogram som håller pekarlås och en aktiv skärmdelning. Döda kompositören | Tangentbord och mus når återställningsvyn eller den nya kompositören **innan något program återanslutit**. Pekaren är inte låst. Skärmdelningens capability ger `CAP_REVOKED` |
| `compositor-kill-scanout` | Samma, med testprogrammets buffert på skärmen | Visningsdrivrutinen visar inte längre programmets buffert efter återtagandet |

### 5. Vad "nollkopiering" betyder

Nollkopiering i ADR-0019 betyder **ingen kopia vid överlämningen** från programmet till kompositören:
bufferten delas i stället för att skickas. Det betyder inte att pixlarna når skärmen utan att läsas
igen. En CPU-kompositör läser fortfarande programmens pixlar och skriver den sammanfogade bilden, varje
bild, i proportion till de skadade områdena. Bara direkt scanout slipper den kostnaden helt.

Den kostnaden ska mätas när kompositören finns, med samma historik som övriga mätningar (TESTING.md):
skadeområdenas storlek, antal fönster och upplösning (t.ex. 1080p och 4K), som tid per bild och
CPU-andel.

### 6. Första verktygslåde-PR:en: en vertikal skiva

Verktygslådan börjar inte med många widgets, utan med en liten skiva som prövar kontraktet hela vägen:

- Ett fönster med några få widgets, **fokus och tangentbordsnavigering**, **semantiskt träd** och
  **hela buffertens livscykel**: rita, commit, `presented`/`discarded`, återanvändning efter `release`.
- **Testbackenden (headless) får inte alltid släppa buffertar direkt**, eftersom det döljer
  livscykelfel. Den ska kunna:
  - fördröja `release` godtyckligt länge,
  - kassera bilder (`discarded`) och dölja ytan (inga "rita nästa bild"-signaler),
  - låta en acquire-punkt aldrig signaleras,
  - svara `WOULD_BLOCK` och sedan väcka med rätt händelse,
  - simulera att motparten försvinner (`PEER_DEAD`) och ge en ny anslutning.
- Linux-fönsterbackenden kör **samma flöde**. Fler widgets byggs först när skivan klarar alla fall ovan
  i båda backends.

## Alternativ som övervägdes

- **Ändra ADR-0019 direkt:** beslutade ADR:er ändras inte i sak (adr/README.md). Preciseringarna får
  en egen ADR, och ADR-0019 får en hänvisning hit i statusraden så att ingen läser den utan den här.
- **Ett sammanlagt commit-tak per klient i stället för en budget:** begränsar köerna men inte resurser
  som lever längre än en köpost (mappningar, väntobjekt).
- **Låta kärnan ta tillbaka skärmen vid krasch:** kärnan ritar bara vid panik (ADR-0019) och ska inte
  ha grafikkod. Övervakaren och visningsdrivrutinen finns redan i användarläge.
- **Automatisk återstart av skärmdelning efter krasch:** bekvämt men bryter mot principen att inspelning
  bara sker med ett aktivt, synligt medgivande.

## Konsekvenser och accepterade nackdelar

- Kompositören behöver en liten `unsafe`-modul för läsning av delat minne, eller kopierar skadade
  områden. Båda kostar: granskning respektive minnesbandbredd.
- Visningsdrivrutinen får en egen enkel återställningsvy, alltså lite egen ritkod.
- Budgetar och tidsgränser per klient är mer att konfigurera och testa.
- Testbackenden blir mer komplicerad än en som alltid släpper direkt. Det är avsikten.

# ADR-0019: Grafiskt gränssnitt helt i användarläge: kompositör, ytkontrakt och verktygslåda

- **Status:** Beslutad. Kompletterad av [ADR-0020](0020-ytkontraktets-livscykel-och-aterhamtning.md), som ska läsas tillsammans med den här
- **Typ:** Arkitektur
- **Datum:** 2026-12-09

## Sammanhang

Grafiskt gränssnitt ligger i 0.12 i färdplanen, och [GUI.md](../GUI.md) beskriver designriktningen för
skrivbordet men lämnar medvetet öppet var gränserna går (avsnitt 9: kompositör, rendering,
fönsterprotokoll och processgränser). Systemets ägare vill att en extern AI (t.ex. GPT) ska kunna hjälpa
till att skriva GUI-koden. Det fungerar bara om gränserna är låsta **innan** någon skriver en rad, annars
byggs något som måste göras om när IPC, capabilities och delat minne finns på riktigt.

Två saker ska avgöras: om något av GUI:t ska ligga i kärnan, och vilket kontrakt som gäller mellan
program och den process som äger skärmen.

Läget i dag (december 2026, kontrollerat mot källorna):

- **Wayland** är ett protokoll, inte en server: varje kompositör implementerar det själv. En yta
  (`wl_surface`) har dubbelbuffrat tillstånd (buffert, skadade områden m.m.) som tillämpas atomiskt vid
  `commit`. Bufferten ägs av programmet, och kompositören säger till när den inte längre används
  (`wl_buffer.release`). Explicit synkronisering (`linux-drm-syncobj-v1`, i *staging*) ersätter den
  implicita: programmet anger när GPU:n är klar med bufferten (acquire) och kompositören när den inte
  längre behöver den (release). Skärminspelning har standardiserats som `ext-image-copy-capture-v1`
  (också staging), men protokollet har ingen egen åtkomstkontroll; vem som får använda det avgör varje
  kompositör.
- **Fuchsia Flatland** (Scenic) är ett 2D-gränssnitt med rektangulära lager. Programmet samlar ändringar
  och gör dem gällande atomiskt med `Present()`, med väntehändelser som måste vara signalerade innan
  innehållet visas. Kompositören skickar `OnNextFrameBegin` (dags att rita nästa bild) och
  `OnFramePresented` (med tidsåterkoppling). Bilder allokeras via `Allocator` och överförs utan
  kopiering. Varje session körs på egen dispatcher så att en klient inte påverkar andras inlämningar,
  och lager kan gå direkt till skärmens hårdvaruplan eller renderas med Vulkan.
- **Redox Orbital** är display-server, fönsterhanterare och kompositör i en enda process. Program
  använder biblioteket `orbclient`. Rendering sker med CPU (firmware-framebuffer via `vesad`, LLVMpipe,
  VirtIO 2D i virtuella maskiner); GPU-acceleration saknas. Orbital fick ändå ett GTK3-gränssnitt och
  bråkdelsskalning under 2026, och SDL, winit, softbuffer, Slint, Iced och egui fungerar. Lärdomen: en
  enkel CPU-väg räcker långt, och det som avgör nyttan är vilka befintliga bibliotek som kan portas.
- **Erfarenheter från äldre system:** i X11 kan varje klient läsa all inmatning och alla pixlar.
  Windows NT 4.0 flyttade fönster- och grafikhanteringen (win32k) in i kärnan av prestandaskäl, och den
  delen har sedan varit en av Windows mest utnyttjade attackytor.

## Beslut

### 1. Inget GUI i kärnan

All grafik, fönsterhantering, textrendering och inmatningstolkning ligger i användarläge. Kärnan
tillhandahåller bara de generella mekanismer som står under "Krav på kärnan" nedan, och inget av dem är
specifikt för grafik.

Kärnans framebufferkonsol finns kvar för tidig start och panik. När skärmen lämnats över till
användarläge ritar kärnan där bara vid panik, när systemet ändå stannar.

### 2. Komponenter

```
 program (verktygslådan)    skrivbord/panel (program)    systemdialoger
         │                          │                          │
         └──── ytor + buffertar (delat minne), via IPC ────────┘
                                    │
                              kompositör  ◄── inmatning (drivrutin, delad kö)
                                    │
                     visningsdrivrutin (framebuffer, senare GPU)
                                    │
                                 hårdvara
```

| Komponent | Ansvar | Capabilities den behöver |
|---|---|---|
| **Visningsdrivrutin** | Ställer in skärmläge, visar färdiga bilder, signalerar vblank | Framebuffer/MMIO, senare GPU och DMA via IOMMU |
| **Kompositör** (en process) | Äger skärmen och all inmatning. Tar emot ytor från program, sätter ihop bilden, levererar inmatning till ytan med fokus, ritar betrodda systemytor | Visnings-capability, inmatnings-capability. Inga filer, inget nätverk |
| **Verktygslåda** (bibliotek) | Länkas in i varje program. Layout, widgets, text och rendering i programmets egen buffert | Inga egna; programmets |
| **Skrivbord, panel, startmeny, widgets** (GUI.md avsnitt 2) | Vanliga program | Bara det de uttryckligen fått, t.ex. en fönsterlista |

Fönsterhanteringens *policy* (placering, arbetsytor, viewports i GUI.md avsnitt 5) ligger i kompositören
från början, som i Orbital och Wayland-kompositörer, men styrs av deklarativ konfiguration (GUI.md
avsnitt 7), inte av kod som laddas in i kompositören. En egen fönsterhanterarprocess vid sidan av
kompositören (X11-modellen) väljs inte nu.

### 3. Kontraktet mellan program och kompositör

Kontraktet låses här på **begreppsnivå**. Den binära formen skrivs i det IDL som väljs för IPC
([IPC.md](../IPC.md), öppen fråga) när IPC finns. Allt nedan är krav på designen, inget av det är byggt.

**Ytor och roller**

- En **yta** är en capability: ett handtag till en ändpunkt hos kompositören med en bricka
  ([CAPABILITIES.md](../CAPABILITIES.md)). Program skapar ytor via en anslutning som de fått av den som
  startade dem; det finns ingen global namnrymd att leta upp kompositören i.
- En yta får en **roll** en gång: fönster, popup eller underyta (del av en annan yta, t.ex. en video).
  Rollen kan inte bytas.
- Kompositören bestämmer storlek, position och stapling. Programmet kan föreslå, aldrig tvinga, och kan
  inte placera sig över en annan app eller över betrodda systemytor.

**Buffertar och överlämning (nollkopiering)**

- En buffert är ett **minnesobjekt** (ADR-0017 krav 5) som programmet allokerar ur **sin egen
  minnesbudget** och delar med kompositören **med bara läsrätt**. Kompositören skriver aldrig i
  programmets buffert, och programmet ser aldrig något av kompositörens minne.
- Bufferten beskrivs av storlek, radlängd (stride) och pixelformat i meddelandet, inte i bufferten.
  Kompositören kontrollerar att beskrivningen ryms i minnesobjektet innan den används. Första formatet
  är 32 bitar per pixel, sRGB med förmultiplicerad alfa; fler format förhandlas senare.
- Ett delat buffertobjekt **kan inte krympas** medan kompositören har det mappat. Kompositören får aldrig
  råka ut för sidfel för att programmet ändrat sitt minne (det kända `wl_shm`-problemet, där ett program
  som krymper sin fil kan få kompositören att krascha).
- Programmet skriver aldrig i en buffert efter att ha lämnat över den, förrän kompositören släppt den.
  **Ett program som bryter mot det får bara trasiga bilder i sitt eget fönster.** Kompositören behandlar
  pixlar som otillförlitliga bytes, tolkar dem aldrig och får aldrig krascha eller hänga av dem.

**Tillstånd, commit och synkronisering**

- Ytans tillstånd (buffert, skadade områden, skala, underytors placering) är dubbelbuffrat och blir
  gällande **atomiskt vid commit**, som i Wayland och Flatland. Underytor kan commit:as tillsammans med
  sin förälder, så att en bild aldrig visas halvfärdig.
- **Skadade områden** (damage) anges i buffertkoordinater, så att kompositören bara behöver läsa och
  rita om det som ändrats.
- **Explicit synkronisering från början.** Varje commit kan bära en acquire-punkt (programmet eller
  GPU:n är klar med bufferten) och får en release-punkt (kompositören är klar med den). Punkterna är
  vänteobjekt enligt ADR-0017 krav 3 och 7, så att ett program kan vänta på release, inmatning och sina
  andra händelser i ett och samma anrop. Ingen implicit synkronisering byggs, eftersom den är svår att
  ta bort när GPU:er kommer in (Linuxvärlden går mot explicit synkronisering).
- **Mottryck:** varje yta har ett fast tak för obehandlade commits (förslag: 2). Över taket får
  programmet `WOULD_BLOCK`. Kompositören buffrar aldrig obegränsat (IPC.md).

**Bildtakt**

- Kompositören skickar **"rita nästa bild"** till ytor som syns och **"visad"** med monoton tidsstämpel
  (samma tid som tidssidan, ADR-0017 krav 4) och om bilder tappats. Ett program ritar inte i otakt, och
  en yta som inte syns får inga signaler, så att dolda program inte drar ström.
- Ett program som inte vill rita (t.ex. en editor i vila) ska använda 0 % CPU.

**Inmatning**

- Kompositören är **den enda** som tar emot rå inmatning. Den levererar händelser till ytan med fokus,
  i ytans koordinater, och till ingen annan.
- Ett program kan **inte ta fokus själv**. Det kan be om aktivering med ett engångsbevis som det fått i
  samband med en användarhandling (som Waylands `xdg-activation`), och kompositören avgör.
- Att låsa eller fånga pekaren (spel, fjärrskrivbord) kräver en synlig handling från användaren och
  syns medan det pågår. Escape-vägen ut ur ett lås ägs av kompositören och kan inte stängas av.
- **Ingen inmatning kan injiceras** i ett annat program. Automatisering och hjälpmedel (skärmläsare,
  fjärrstyrning) kräver en egen capability som användaren ger och som syns medan den används.
- Globala kortkommandon registreras hos kompositören och ger en händelse, aldrig tangenttryckningarna
  (GUI.md avsnitt 8).

**Pixlar, urklipp och dra-och-släpp**

- **Inget program kan läsa ett annat programs pixlar.** Skärmdump, skärminspelning och skärmdelning
  kräver en uttrycklig capability som användaren ger i kompositörens egen dialog, gäller en vald källa
  (ett fönster eller en skärm), syns medan den används och kan återkallas. Användarens egen skärmdump
  (t.ex. PrtScn) tas av kompositören, och användaren väljer var den sparas.
- Urklipp och dra-och-släpp förmedlas av kompositören som en **engångs-capability** till mottagaren,
  bara vid en användarhandling (klistra in, släppa). Ingen fri läsning i bakgrunden.
- Titlar och ikoner för fönsterlistor lämnas bara ut till program som har en capability för det.

**Betrodda systemytor**

- Lösenord, capability-förfrågningar (powerbox) och återställningsdialoger ritas av kompositören eller
  en betrodd systemprocess, i ett lager som vanliga program inte kan täcka. Kompositören reserverar en
  synlig markering för dem som vanliga program inte kan rita, så att en falsk dialog går att känna igen
  (GUI.md avsnitt 7).

**Fel och återhämtning**

- Ett program som dör: kompositören tar bort dess ytor och släpper dess buffertar. Inget annat påverkas.
- Kompositören som dör: program får `PEER_DEAD` (IPC.md), en övervakare startar om den, och program som
  stöder det återansluter och ritar om. En krasch i kompositören får aldrig låsa systemet, och användaren
  ska alltid ha en väg tillbaka (t.ex. en textkonsol).
- Kompositörens meddelandetolk är säkerhetskritisk och ska fuzzas (TESTING.md).

**Skalning och skärmar**

- Kompositören talar om föredragen skala per yta (även bråkdelar, t.ex. 1,25), och programmet ritar i
  rätt upplösning i stället för att kompositören skalar om. Flera skärmar med olika skala hanteras av
  kompositören (GUI.md avsnitt 5).

### 4. Krav på kärnan (byggs inte nu, får inte omöjliggöras)

Inget av detta är grafikspecifikt, och det mesta finns redan som krav i andra dokument. Tabellen säger
vad GUI:t förutsätter, så att 0.5 och 0.6 inte byggs på ett sätt som stänger dörren. Färdplanen ändras
inte av den här ADR:en.

| # | Krav | Innebörd | Finns redan i | När (enligt färdplanen) |
|---|---|---|---|---|
| G1 | **Delade minnesobjekt med rättighet per mappning** | Samma objekt mappat läs-skriv hos programmet och bara läs hos kompositören. Storleken låst medan det delas (inga sidfel hos mottagaren). Räknas mot ägarens budget | ADR-0017 krav 5, RT7 i ADR-0018 | 0.6 |
| G2 | **IPC med capability-överföring och notifieringar** | Anrop/svar för små förfrågningar, notifiering för "rita nästa bild" och release | IPC.md, CAPABILITIES.md | 0.5 |
| G3 | **Ett väntanrop för allt** | Ett program väntar på inmatning, release, timer och IPC samtidigt | ADR-0017 krav 3 och 7 | 0.5 |
| G4 | **Skärmen som capability** | Framebuffer och senare GPU-enhet som capability som bara visningsdrivrutinen och kompositören får. Kärnans konsol släpper skärmen vid överlämningen | ROADMAP 0.6 (drivrutiner i användarläge), HARDWARE_PORTABILITY.md | 0.6 |
| G5 | **Inmatning i användarläge** | Tangentbord och mus från drivrutiner till en enda mottagare via delad kö. Dagens PS/2-ringar i kärnan flyttar ut med drivrutinerna | ROADMAP 0.5–0.6 | 0.5–0.6 |
| G6 | **Tid och bildtakt** | Monoton tid utan systemanrop, engångstimrar med hög upplösning. Vblank är en notifiering från visningsdrivrutinen, inte från kärnan | ADR-0017 krav 4, RT4 | 0.5–0.6 |
| G7 | **Förutsägbar latens** | Kompositören och inmatningsvägen kan få hög prioritet via de capabilities som ADR-0018 inför, med prioritetsarv vid IPC. GUI:t ska fungera utan realtidsklass, och ljudets realtidstrådar ska inte störas av kompositören | ADR-0018 RT1, RT2 | 0.5 |
| G8 | **Budget** | Grafikminne räknas mot det program som allokerar det, inte mot kompositören, så att ett program inte kan tömma kompositörens minne genom att skapa ytor. Kompositören har tak för antal ytor per klient | CAPABILITIES.md (budget per process) | 0.5 |

**GPU-strategin avgörs inte här.** Den utreds separat före 0.12 (ADR-0017). Kontraktet ovan är skrivet
så att det fungerar både med buffertar som ritats av CPU:n och med GPU-buffertar, vilket är skälet till
att synkroniseringen är explicit från början.

### 5. Verktygslådan

- **Eget crate**, utvecklat och testat på Linux innan det kopplas in i systemet, på samma sätt som DFS
  (ADR-0010). Namnet bestäms i första PR:en.
- **Kärnan i biblioteket är `no_std` + `alloc`** och har ingen plattformskod. Plattformen nås via ett
  abstrakt gränssnitt (en trait för ytor): få en buffert att rita i, lämna över den med skadade områden,
  ta emot händelser och "rita nästa bild". Gränssnittet speglar kontraktet i avsnitt 3, så att
  Disruption-backenden blir en tunn översättning.
- **Tre backends:** headless (för tester, ritar i minnet), Linux-fönster (för utveckling) och Disruption
  (när IPC och delat minne finns). Bara backends får använda `std`.
- **CPU-rendering först.** Det fungerar i QEMU utan GPU och räcker, som Orbital visar, långt. GPU-vägen
  läggs till efter GPU-utredningen utan att API:t för program ändras.
- **Tema:** ADR-0016:s palett är standardtemat, och widgets refererar till roller (bakgrund, normal,
  ljus, dämpad, grön, cyan, gul, röd), aldrig till färgvärden. Tema, layout och beteende hålls åtskilda
  (GUI.md avsnitt 3).
- **Text:** ingen hårdkodad text. Allt användaren ser kommer via meddelande-ID (ADR-0006, DESIGN.md
  i18n). Verktygslådans egna texter (t.ex. "Avbryt") har engelska och svenska från början.
- **Tillgänglighet från start:** varje widget har ett semantiskt träd (roll, namn, tillstånd) som en
  hjälpmedelstjänst kan läsa via capability, och allt ska gå att använda med tangentbordet. Att lägga
  till det i efterhand är dyrt.
- **Determinism:** samma indata och samma storlek ger exakt samma pixlar, så att bildjämförelser i
  tester (golden images) fungerar.

### 6. Regler för externa bidragsgivare och AI (t.ex. GPT)

Gäller allt GUI-arbete. Den som skickar in koden ansvarar för den, oavsett vem eller vad som skrev den
(CONTRIBUTING.md).

1. **Läs först:** den här ADR:en, [GUI.md](../GUI.md), [CONTRIBUTING.md](../../CONTRIBUTING.md) och
   ADR-0016. Kontraktet i avsnitt 3 ändras bara genom en ny ADR.
2. **Ingen kod mot påhittade API:er.** Disruptions IPC och systemanrop för grafik finns inte än. Koden
   skrivs mot trait-gränssnittet i verktygslådan, inte mot gissade systemanrop.
3. **`no_std` + `alloc`** i verktygslådans kärna. `std` bara i backends.
4. **`unsafe` är förbjudet** i verktygslådans kärna (`#![forbid(unsafe_code)]`). I backends bara där det
   krävs, med en `// SAFETY:`-kommentar per block och listat i `docs/UNSAFE.md` när den listan finns.
   `unsafe` för prestanda (t.ex. SIMD) kräver en mätning som visar vinsten och en egen granskning.
5. **Inga panik på indata.** Felaktig storlek, okända händelser och slut på minne ger fel (`Result`),
   aldrig panik eller krasch.
6. **Licenser:** ingen GPL-, LGPL- eller AGPL-kod, varken kopierad eller som beroende. MPL bara som
   inspiration. MIT, Apache-2.0, BSD, zlib och ISC är tillåtna **efter att licensen verifierats för den
   komponent, fil och version som används**, med notis i THIRD_PARTY_NOTICES.md (samma policy som
   ADR-0017). Typsnitt under SIL OFL får följa med som separata datafiler efter samma kontroll.
7. **Nya beroenden motiveras** (CONTRIBUTING.md regel 5). Färre är bättre: verktygslådan länkas in i
   varje program.
8. **Tester krävs:** enhetstester per widget, bildjämförelse i headless-backenden, fuzzning av
   händelsesekvenser och layoutindata. Tester luckras aldrig upp för att få grön CI.
9. **Inga hårdkodade färger eller texter** (avsnitt 5).
10. **Resurser:** ingen busy-loop, ingen omritning utan skada eller "rita nästa bild", minnesanvändning
    mäts. Ett program i vila använder 0 % CPU.
11. **Små PR:er**, dokumentation i samma commit som koden och ett fragment i `changelog.d/`.
    Kommentarer och dokumentation på svenska, identifierare på engelska.
12. **Granskningsfynd** för GUI-koden (verktygslåda, kompositör, visningsdrivrutin) numreras **GUI-NNN**
    och redovisas per ID, som DOS-NNN och DFS-NNN.

### 7. Ordning

Färdplanen ändras inte. Inom den gäller:

1. Den här ADR:en (före all GUI-kod).
2. Verktygslådan kan byggas nu, parallellt och fristående på Linux, som DFS.
3. Protokollet mellan program och kompositör skrivs i IDL när IPC finns (0.5).
4. Kompositör och visningsdrivrutin på framebuffern i QEMU när delat minne och drivrutiner i
   användarläge finns (0.6 och framåt).
5. Grundläggande GUI enligt färdplanen (0.12), efter GPU-utredningen.

## Alternativ som övervägdes

- **Grafik eller fönsterhantering i kärnan** (som win32k i Windows NT): snabbare på 1990-talets
  hårdvara, men en enorm attackyta i ring 0. Bryter mot ADR-0003. Nollkopiering via delat minne ger
  det mesta av prestandan utan risken.
- **X11-modellen** (en server där alla klienter ser all inmatning och kan läsa alla pixlar): oförenlig
  med capability-modellen och integritetskraven i GUI.md avsnitt 8.
- **Wayland som eget protokoll:** beprövad modell som vi lånar begrepp från (yta, commit, release,
  explicit synk), men protokollet bygger på Unix-fildeskriptorer och Linux-specifika buffertar
  (`wl_shm`, dmabuf), och viktiga delar som skärminspelning saknar åtkomstkontroll i protokollet. En
  **Wayland-brygga** för Linuxprogram under Linux-personligheten (ADR-0017) är möjlig senare, som
  översättning till vårt kontrakt. Den beslutas inte här.
- **Scengraf per program, som Flatland:** kraftfullare (nästlade vyer, lager direkt till hårdvaruplan),
  men större och mer att specificera innan något fungerar. Vi börjar med ytor och underytor. En scengraf
  kan läggas till senare genom en ny ADR utan att buffertkontraktet ändras.
- **Porta Orbital:** visar att en enkel CPU-väg fungerar, men Orbital saknar den åtkomstkontroll vi
  kräver. Används som inspiration; licensen verifieras om kod någonsin återanvänds.
- **Vänta med kontraktet till 0.12:** då skrivs verktygslådan mot ett påhittat gränssnitt och får byggas
  om. Det var hela skälet till att skriva den här ADR:en nu.

## Konsekvenser och accepterade nackdelar

- **Kompositören blir en del av den betrodda kärnan för GUI:t**: den ser all inmatning och alla pixlar.
  Den måste hållas liten, ha minimala capabilities (inga filer, inget nätverk) och fuzzas.
- CPU-rendering är långsam vid hög upplösning tills GPU-vägen finns.
- Buffertar per yta kostar minne (minst två per fönster för dubbelbuffring). Det räknas mot programmets
  budget, vilket är avsiktligt men gör att GUI-program syns tydligt i minnesmätningarna.
- Varje befintligt GUI-bibliotek (SDL, winit, Slint, egui och andra) behöver en egen backend för att
  fungera, och Linuxprogram behöver en Wayland-brygga. Orbital visar att det är där nyttan avgörs.
- Säkerhetskraven (inget fokus utan användarhandling, ingen injicerad inmatning, skärminspelning bara
  med capability) gör vissa program svårare att porta, t.ex. fjärrstyrning och automatiseringsverktyg.
  Det är avsiktligt.

## Öppna frågor

- IDL för protokollet (samma fråga som i IPC.md).
- Färghantering, HDR och fler pixelformat.
- Bibliotek för textformning och rendering av Unicode (licens och storlek).
- Hur Wayland-bryggan och XWayland-motsvarigheten ska se ut.
- Protokoll för hjälpmedel (semantiska träd mellan program och hjälpmedelstjänst).
- Flera GPU:er och skärmar på olika GPU:er (hör till GPU-utredningen).

## Källor (hämtade 2026-12-09)

- Wayland-protokollen: [wayland.app/protocols/wayland](https://wayland.app/protocols/wayland),
  [linux-drm-syncobj-v1](https://wayland.app/protocols/linux-drm-syncobj-v1),
  [ext-image-copy-capture-v1](https://wayland.app/protocols/ext-image-copy-capture-v1)
- Fuchsia Flatland: [översikt](https://fuchsia.googlesource.com/fuchsia/+/main/docs/concepts/ui/scenic/flatland/index.md),
  [tidslinje](https://fuchsia.googlesource.com/fuchsia/+/main/docs/concepts/ui/scenic/flatland/timeline.md)
- Redox: [Graphics and Windowing](https://doc.redox-os.org/book/ch04-09-graphics-windowing.html),
  [Phoronix, juli 2026](https://phoronix.com/news/Redox-OS-June-2026)

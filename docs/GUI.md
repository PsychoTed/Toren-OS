# Disruption OS – GUI och skrivbordsmiljö

**Status:** Koncept / framtida designriktning. Inte ett implementationsbeslut eller en del av den aktuella kärnans färdplan.

## 1. Grundfilosofi

Skrivbordet är en konfiguration, inte en påtvingad arbetsmodell. Användaren ska kunna forma sin arbetsmiljö utan att behöva byta operativsystem eller skrivbordsmiljö.

- Bevara användbara etablerade koncept, men gör dem valfria.
- Ingen funktion ska utformas på ett visst sätt enbart för att andra operativsystem alltid gjort så. Förändring för förändringens egen skull är inte heller ett mål.
- GUI:t ska minska behovet av att skriva kommandon, inte ersätta terminalen eller kräva att användaren lär sig ett nytt kommandospråk.
- Visuell navigering ska vara snabb, logisk och hierarkisk, utan onödiga kedjor av dialoger och underfönster.
- Ett fungerande standardskrivbord ska finnas från början. Anpassning är en möjlighet, inte ett krav.

## 2. Modulärt skrivbord

Samma skrivbordsmiljö ska kunna representera en traditionell ikonbaserad arbetsyta, en projektorienterad miljö, en produktionsstation eller en helt avskalad yta.

| Komponent | Funktion |
|---|---|
| Application Navigator | Visuellt programträd med kategorier och snabb navigering. Startmenyns funktion bevaras. |
| Taskbar | Aktiva program och fönster. |
| Quick Launch | Genvägar till program, dokument och systemfunktioner. |
| Desktop Surface | Ikoner, mappar och genvägar på skrivbordet. |
| Workspace Manager | Arbetsytor och deras presentation. |
| Command Palette | Alternativ snabb ingång till program, resurser och handlingar. |
| Notification Center | Notifikationer och systemhändelser. |
| System Monitor | Resursanvändning och säkerhetsstatus. |
| Widget Surface | Dynamiskt innehåll och interaktiva komponenter. |
| Project Navigator | Projektorienterad navigering bland resurser. |

Komponenterna ska så långt det är praktiskt möjligt kunna placeras, kombineras, döljas och visas oberoende av varandra. Startknappen behöver exempelvis inte vara en del av aktivitetsfältet. Snabbikoner ska kunna användas även utan ett traditionellt aktivitetsfält.

### Startmenyn

Startmenyn är inte den obligatoriska huvudingången till systemet, men dess funktion är viktig. Ett visuellt, logiskt uppdelat träd ska göra det möjligt att hitta program och funktioner utan att känna till deras namn eller skriva kommandon.

En sökfunktion eller command palette är ett komplement, inte ett krav för navigering. Användaren ska kunna välja en klassisk startknapp, en fristående navigator eller andra presentationer av samma underliggande funktion.

## 3. Theme, Layout och Behaviour

Dessa tre egenskaper hålls åtskilda:

| Egenskap | Bestämmer |
|---|---|
| Theme | Färger, typografi, ikoner, dekorationer och visuellt uttryck. |
| Layout | Komponenternas placering, storlek och synlighet. |
| Behaviour | Interaktion, automatisk döljning, navigering och fönsterbeteende. |

Att byta tema ska inte förändra arbetsmodellen. Att ändra layout ska inte kräva ett nytt tema. En användare ska kunna kombinera traditionella och moderna lösningar efter behov.

Färdiga profiler kan kombinera dessa egenskaper, men ska inte begränsa fortsatt anpassning.

## 4. Självständiga arbetsytor

En arbetsyta (workspace) är mer än en samling öppna fönster. Den kan ha egna komponenter, egen layout, eget tema och egna beteenden.

Exempel:

| Egenskap | Privat | Utveckling | Musikproduktion | Produktionsstation |
|---|---|---|---|---|
| Skrivbordsikoner | Många | Valfritt | Nej | Nej |
| Startknapp | Ja | Ja | Valfritt | Valfritt |
| Aktivitetsfält | Nederkant | Vänsterkant | Automatiskt dolt | Nej |
| Projektpanel | Nej | Ja | Ja | Valfritt |
| Systemövervakning | Valfritt | Ja | Valfritt | Ja |
| Dynamiskt innehåll | Valfritt | Valfritt | Ja | Ja |

Tabellen är ett exempel, inte en uppsättning obligatoriska profiler.

Komponenter ska kunna vara globala eller lokala för en arbetsyta. Användaren kan exempelvis behålla samma startknapp och aktivitetsfält vid byte mellan ett traditionellt skrivbord och en produktionsyta, eller välja helt olika uppsättningar.

Arbetsytor bör kunna bevara sin konfiguration och sitt tillstånd mellan sessioner. Återställning av programmens interna tillstånd beror på vad respektive program stödjer.

## 5. Fysiska skärmar och virtuella skrivbord

En fysisk skärm är inte samma sak som ett skrivbord. Inspirerat av äldre Linuxmiljöers virtuella skrivbord ska presentationen av arbetsytor vara oberoende av antalet fysiska skärmar.

```text
Physical Display(s)
        |
     Viewport(s)
        |
     Workspace(s)
        |
Windows & Desktop Components
```

En viewport är en presentationsyta för en arbetsyta. Modellen är konceptuell och anger inte ett färdigt compositor-API.

Följande presentationsformer ska kunna övervägas:

- **Traditional:** En arbetsyta per fysisk skärm.
- **Split:** Flera självständiga arbetsytor sida vid sida på samma skärm.
- **Grid:** Flera arbetsytor i ett rutnät.
- **Extended:** En arbetsyta över flera fysiska skärmar.
- **Dynamic:** Flytta, förstora, förminska och omplacera arbetsytor.
- **Overview:** Överblick över flera arbetsytor, med levande innehåll där resurserna tillåter det.

Exempel med tre skärmar och fem arbetsytor:

```text
+----------------+ +----------------+ +----------------+
| Dokumentation  | |                | | Musikspelare   |
|----------------| |   Utveckling   | |----------------|
| Systemmonitor  | |                | | QEMU / test    |
+----------------+ +----------------+ +----------------+
```

QEMU-arbetsytan ska exempelvis kunna expandera till hela högra skärmen utan att musikarbetsytan förstörs. En hel arbetsyta ska kunna flyttas mellan skärmar utan att användaren behöver flytta varje fönster individuellt.

Skärmkonfigurationer bör kunna sparas och återställas, exempelvis vid dockning och frånkoppling av en bärbar dator.

## 6. Skrivbordet som arbetsverktyg

Skrivbordet behöver inte vara en passiv bakgrund för programfönster. Det kan även vara en aktiv del av arbetet.

En produktionsstation kan exempelvis visa körschema, maskinstatus, arbetsinstruktioner och statistik direkt på arbetsytan. En musikarbetsyta kan visa projektresurser och ljudrelaterade verktyg. En annan arbetsyta kan samtidigt ha tusen traditionella ikoner.

Det ska vara samma operativsystem och samma skrivbordsmiljö, inte separata produkter.

## 7. Konfiguration och återställning

Deklarativa, versionshanterade konfigurationer föredras framför att varje layout kräver egen programkod. Detta är en föreslagen designriktning.

Konfigurationer bör kunna sparas, exporteras, importeras och delas. Ett tema eller en layout ska inte behöva exekvera godtycklig kod för att fungera.

Det ska alltid finnas en tillgänglig återställningsväg till en fungerande standardlayout, även om användaren har dolt alla navigeringskomponenter. Systemkritiska säkerhetsdialoger får inte kunna döljas eller förfalskas genom vanlig skrivbordskonfiguration.

## 8. Säkerhet och resursanvändning

GUI:t ska följa Disruption OS befintliga principer om capabilities, minsta privilegium, isolering och liten kärna.

- Grafiska komponenter och widgets får inte automatiskt ärva användarens eller skrivbordets samtliga rättigheter.
- Åtkomst till filer, nätverk, enheter och systemtjänster ska följa capability-modellen.
- Presentation och systemfunktioner ska hållas åtskilda så att olika visuella komponenter kan använda samma kontrollerade gränssnitt.
- Fel i en komponent bör så långt möjligt isoleras från övriga arbetsytor.
- Effekter, animationer och levande förhandsvisningar ska vara valfria och anpassas efter tillgängliga resurser.
- **Inmatning:** inget program eller widget får läsa tangentbord, mus eller annan inmatning globalt. Inmatning levereras bara till det fönster som har fokus. Globala kortkommandon registreras via systemet och ger bara en händelse, aldrig tangenttryckningarna i sig (skydd mot keyloggers, som i X11 där alla program kan läsa all inmatning).
- **Urklipp:** att läsa urklippet kräver en capability. Ett program får normalt bara det användaren klistrar in i det, när hen gör det, inte fri läsning i bakgrunden.
- **Skärminnehåll:** bara compositorn får läsa andra fönsters pixlar (för Overview, levande förhandsvisningar och liknande). Program och widgets får det aldrig som standard. Skärminspelning och skärmdelning kräver en uttrycklig capability som användaren ger via systemets egen dialog och som syns medan den används.

## 9. Öppna frågor

Följande är ännu inte beslutade och ska utredas först när grafikutvecklingen blir aktuell:

- Compositor, rendering, fönsterprotokoll och komponenternas processgränser: processgränserna och
  kontraktet mellan program och kompositör är beslutade i
  [ADR-0019](adr/0019-gui-i-anvandarlage.md), preciserat i [ADR-0020](adr/0020-ytkontraktets-livscykel-och-aterhamtning.md). Protokollets binära form och GPU-strategin är fortfarande öppna.
- Hur inmatningsfokus, skalning, DPI och upplösning hanteras när flera arbetsytor visas samtidigt eller flyttas mellan skärmar.
- Hur arbetsytor som sträcker sig över flera skärmar representeras och om samma arbetsyta kan visas på flera platser samtidigt.
- Säker hantering av externa widgets, importerade konfigurationer och betrodda systemdialoger.
- Tillgänglighet, tangentbordsnavigering och återställningsväg.
- Vilket standardskrivbord som ger bäst balans mellan begriplighet och flexibilitet.

## 10. Avgränsning

Detta dokument bevarar designidéerna för framtiden. Det ändrar inte kärnans nuvarande utvecklingsordning. Inga specifika grafikbibliotek, compositorer, drivrutiner eller GUI-API:er väljs här.

När GUI-utvecklingen blir aktuell bör den börja med minsta fungerande grafiska miljö och verifieras stegvis. Flexibiliteten ska växa ur en fungerande grund, inte kräva att alla ovanstående funktioner implementeras samtidigt.

**Användarens arbetsmiljö, inte utvecklarens föreställning om användarens arbetsmiljö.**

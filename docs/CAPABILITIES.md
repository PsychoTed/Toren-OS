# Capabilities

Status: design, inte implementerat (planerat till v0.5). Invarianterna I1–I5 och I9 i
[SECURITY_MODEL.md](SECURITY_MODEL.md) är kraven. Binär representation står i [ABI.md](ABI.md).

## Vad en capability är

En capability är ett oförfalskbart handtag till ett objekt, med en uppsättning rättigheter. Processen
ser bara ett litet heltal (ett index i sin egen capability-tabell, som en fildeskriptor). Själva
posten ligger i kärnan och kan inte läsas eller ändras av processen.

Objekt kan vara: minnesområde, adressrymd, tråd, IPC-ändpunkt, avbrott, MMIO-område, DMA-område,
tidtagare, och objekt som tjänster i användarläge tillhandahåller (fil, katalog, volym, nätverksuttag,
fönster). För de sista är capabilityn ett handtag till en IPC-ändpunkt hos tjänsten plus en *bricka*
(badge) som tjänsten använder för att veta vilket av sina objekt det gäller.

## Vad kärnan håller och vad tjänsterna håller

Granskningen föreslog att varje capability ska bära objekt, operation, giltighetstid, delegering,
omfattning, återkallelse, ursprung och resursgräns. Alla de egenskaperna ska finnas för användaren,
men **inte allt ska ligga i kärnan**, för då växer kärnan (princip 4). Uppdelning:

| Egenskap | Var den bor | Hur |
|---|---|---|
| Objekt | Kärnan | Pekare till kärnobjekt eller ändpunkt + bricka |
| Operationer (rättigheter) | Kärnan | Bitmask: read, write, execute, map, grant, revoke, ... Kan bara krympa vid delegering (I3) |
| Delegering | Kärnan | Flagga `transferable`. Utan den kan capabilityn inte skickas vidare (I4) |
| Engångs | Kärnan | Flagga `once`: förbrukas vid första användning. Billigt att stödja |
| Återkallelse | Kärnan | Härledningsträd (se nedan) |
| Ursprung | Kärnan | Vem som skapade posten (process-ID + tjänsteidentitet), för `cap list` och logg |
| Omfattning (fil, katalog, volym) | Tjänsten | Filsystemtjänsten vet vad brickan pekar på |
| Giltighetstid (session, 30 s) | Tjänsten / powerbox | Tjänsten återkallar när tiden gått ut. Ingen timer per capability i kärnan |
| Resursgräns (minne, bandbredd, lagring) | Egna budgetobjekt | Minnesbudget och CPU-budget är egna capabilities som kärnan räknar mot. Lagringskvot hålls av DFS |

## Livscykel

1. **Skapa:** kärnan skapar capabilities till kärnobjekt när objektet skapas. En tjänst skapar
   capabilities till sina egna objekt genom att prägla brickor på sin ändpunkt.
2. **Härleda (minska):** en process kan skapa en kopia med färre rättigheter, t.ex. läs-bara från
   läs-skriv. Kopian blir ett barn i härledningsträdet.
3. **Överlåta:** skickas i ett IPC-meddelande (se [IPC.md](IPC.md)). Kräver `transferable` och
   rättigheten `grant`.
4. **Använda:** varje systemanrop slår upp handtaget i processens tabell och kontrollerar
   rättigheterna innan något görs (I1).
5. **Återkalla:** den som har rättigheten `revoke` på en capability kan återkalla alla dess
   ättlingar. När anropet returnerar fungerar inga av dem (I5).
6. **Stänga:** processen släpper sitt handtag. När processen dör släpps alla.

## Återkallelse

- Varje härledning och överlåtelse registreras i ett **härledningsträd** (som seL4:s CDT). Att
  återkalla en nod gör alla noder under den ogiltiga.
- **Capabilities i transit:** en capability som ligger i ett ännu inte levererat IPC-meddelande är en
  nod i trädet. Återkallas den levereras den som ett ogiltigt handtag, och mottagaren får felkoden
  `CAP_REVOKED` när den används.
- **Delat minne:** återkallas en minnes-capability tas mappningen bort i alla adressrymder och TLB:n
  töms på alla kärnor (TLB shootdown) innan återkallelsen returnerar.
- **DMA:** återkallas en DMA-capability tas IOMMU-mappningen bort och IOTLB töms innan återkallelsen
  returnerar. När en drivrutin kraschar räcker återkallelsen inte: enheten tystas också, och utan
  IOMMU sätts buffertarna i karantän (se [HARDWARE_PORTABILITY.md](HARDWARE_PORTABILITY.md), "När en
  drivrutin kraschar").

### Gränsen för återkallelse

**Återkallelse kan inte göra läst data oläst.** Har ett program läst en fil, eller kopierat innehållet
till sitt eget minne, finns kopian kvar efter att capabilityn återkallats. Återkallelse stoppar
*framtida* åtkomst, inget annat. Det här ska stå i gränssnittet där användaren drar tillbaka en
rättighet, så att ingen tror något annat.

## Transparens: `cap list`

Användaren ska kunna se vilka rättigheter ett program har *nu*, inte bara vilka det en gång bad om:

```
$ cap list --process 1042
PROCESS: ImageEditor   PID: 1042   UTGIVARE: (verifierad paketidentitet)

RESURS          ÅTKOMST   GILTIGHET       URSPRUNG
---------------------------------------------------------
image.png       read      session         filväljare
output.png      write     en operation    filväljare
display         render    session         fönstertjänst
audio           -         -               -
network         -         -               -
camera          -         -               -
microphone      -         -               -
```

Samma information finns som `cap list --json` och i det framtida grafiska gränssnittet.

## Behörigheter som överlever omstart

Capabilities i kärnan lever bara så länge processen lever. Att ett program "får behålla" åtkomst till
en mapp mellan körningar sparas av powerbox-tjänsten, kopplat till programmets **paketidentitet +
verifierade utgivare** (se [IDENTITY.md](IDENTITY.md)), så att ett annat program med samma namn inte
kan ärva dem.

## Krav före v0.5: skydd mot resursmissbruk

Härledningsträdet kostar kärnminne för varje capability, och en process som skapar enorma mängder
härledda capabilities skulle kunna äta kärnans minne eller göra återkallelse mycket dyr. Därför är
följande **krav innan capability-systemet implementeras**, inte öppna frågor:

1. **Budget per process:** varje capability-post och varje nod i härledningsträdet dras från en
   budget som processen fått (en del av dess minnesbudget, se MEMORY.md). Tom budget ger `NO_MEMORY`,
   aldrig att kärnans gemensamma minne tar slut.
2. **Den som skapar betalar:** en härledd capability som ges till någon annan belastar den som
   härledde den, så att en process inte kan fylla en annan process budget.
3. **Gräns för trädets djup** (förslag: 64 nivåer), så att en kedja inte kan göras godtyckligt lång.
4. **Avbrytbar återkallelse:** återkallelse av ett stort träd görs i steg som kan avbrytas och
   återupptas (som i seL4), så att den inte låser kärnan. I5 gäller fortfarande: anropet returnerar
   först när alla ättlingar är ogiltiga.
5. **Test:** en process som försöker skapa så många capabilities som möjligt ska stoppas av sin budget
   utan att andra processer påverkas (TESTING.md).

## Öppna frågor

- Ska `once` ingå i v0.5 eller vänta?
- Hur visas capabilities som en tjänst håller *för* ett program (t.ex. filsystemets öppna filer)? Kräver
  ett gemensamt introspektionsprotokoll för tjänster.
- Formell modell (TLA+/Lean) av trädet och I3–I5 innan implementation?

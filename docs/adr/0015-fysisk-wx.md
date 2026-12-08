# ADR-0015: Fysisk W^X i kärnan, kontrollerade JIT-undantag bara i användarläge

- **Status:** Beslutad
- **Typ:** Säkerhetspolicy
- **Datum:** 2026-12-08 (v0.2, rättelse)
- **Ersätter:** [ADR-0007](0007-wx-policy.md)

## Sammanhang

ADR-0007 sade "W^X utan undantag i kärnan" och "dubbelmappning för JIT" utan att definiera vad W^X
betyder när samma fysiska minne kan nås via flera adresser. En extern granskning (Johns, 2026-12-08)
pekade på risken: kärnkoden mappades läs + kör, men allt RAM speglades också läs + skriv via HHDM.

Det stämde. Granskningen per mappning visade 0 brott, men en ny granskning per fysisk sida visade att
**alla 14 kodsidor i v0.2 var skrivbara via HHDM**. `crash hhdm` kunde skriva i kärnkoden utan att
något stoppade det. Varje enskild mappning följde W^X, men det underliggande minnet gjorde det inte.

## Beslut

W^X definieras på tre nivåer:

| Nivå | Definition | Gäller |
|---|---|---|
| **Virtuell W^X** | Ingen enskild mappning är både skrivbar och körbar. | Överallt, alltid. `map()` vägrar. |
| **Fysisk W^X** | Ingen fysisk sida är körbar via någon adress och samtidigt skrivbar via någon annan. | Kärnan, utan undantag. |
| **Kontrollerat JIT-undantag** | En fysisk sida får ha en skrivbar och en körbar vy (dubbelmappning), eller växla mellan skrivbar och körbar. | Bara för en process i användarläge som fått JIT-capability. Aldrig för kärnans egen kod. |

Konkret:

1. Kärnans fysiska avbild (`EXECUTABLE_AND_MODULES` i minneskartan) speglas **bara läsbart** i HHDM.
   Kärnan skriver sina data via sina vanliga adresser, aldrig via HHDM.
2. `audit()` granskar båda nivåerna: virtuella brott, fysiska brott (varje skrivbar mappning jämförs
   mot alla körbara fysiska sidor) och JIT-alias, som räknas separat.
3. Kärnans JIT-mekanism (`mm::jit`) finns för att testa det som senare ges till program. I kärnan
   används den bara av `selftest`, som frigör blocket direkt. Utanför självtestet ska JIT-alias vara 0.
4. Äkta RWX-minne för äldre program (vissa Wine-program, gamla JIT:ar) är fortfarande en uttrycklig,
   synlig capability per program, aldrig standard. Det gäller bara användarläge.

## Alternativ som övervägdes

- **Inte spegla kärnans minne i HHDM alls.** Fungerar också, men skrivskyddat räcker och gör det
  enkelt att läsa kärnans avbild (t.ex. för felsökning).
- **Bara virtuell W^X (som ADR-0007 i praktiken var).** Avvisat: ett alias räcker för att kringgå skyddet.
- **Förbjuda dubbelmappning helt.** Avvisat: bryter JIT-motorer och emulatorer (se COMPATIBILITY.md).

## Konsekvenser och accepterade nackdelar

- Granskningen är dyrare (två genomgångar av alla sidtabeller), men körs bara på begäran.
- Fysisk W^X kontrolleras i dag bara i kärnans halva av adressrymden. När processer finns (v0.5) måste
  granskningen även täcka användarnas adressrymder och alias mellan processer (delat minne).
- Andra vägar till fysiskt minne än CPU:ns sidtabeller, framför allt DMA från enheter, omfattas inte.
  Det kräver IOMMU (v0.6).

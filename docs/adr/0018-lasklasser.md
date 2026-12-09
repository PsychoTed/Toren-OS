# ADR-0018: Låsklasser – användaren styr när data är kryptografiskt tillgänglig

- **Status:** Beslutad (inriktning). Detaljer som tider och standardval bestäms inför v0.8.
- **Typ:** Säkerhetspolicy
- **Kompletterar:** [ADR-0012](0012-nyckelhierarki.md) (nyckelhierarkin är oförändrad, se nedan)
- **Datum:** 2026-12-09

## Sammanhang

Capabilities ([ADR-0004](0004-capabilities.md)) bestämmer **vem** som får läsa data. De säger inget om
**när** datan över huvud taget går att avkryptera. Med dagens design ligger en volymnyckel i RAM från
inloggning till utloggning. En stulen dator som är igång med låst skärm skyddas då bara av
låsskärmen och kärnan, inte av kryptografin.

Johns idé (2026-12-09): användaren ska även kunna bestämma när datan ska vara kryptografiskt
tillgänglig. Det passar projektets filosofi bättre än att kopiera GrapheneOS rakt av.

Förebilder, kontrollerade 2026-12-09:

- **Apple Data Protection** har fyra klasser. Klass A (Complete Protection) kastar den avkrypterade
  klassnyckeln strax efter låsning (10 sekunder om lösenord krävs direkt). Klass B (Protected Unless
  Open) låter program skapa filer medan enheten är låst, genom att packa filnyckeln med ett
  publik-nyckel-protokoll (ECDH över Curve25519). Klass C behåller nyckeln efter första upplåsningen och
  är standard för appdata. Klass D skyddas bara av enhetens nyckel. [1]
- **Android** delar varje användares lagring i Device Encrypted (tillgänglig direkt vid start) och
  Credential Encrypted (kräver PIN, mönster eller lösenord). Dokumentationen beskriver inte att CE-nycklar
  kastas vid skärmlås. [2]
- **GrapheneOS** skyddar i praktiken med automatisk omstart (standard 18 timmar), som för tillbaka
  telefonen till läget före första upplåsning (BFU). [3] iOS (sedan 18.1) och Android (sedan april 2025,
  via Google Play-tjänster) startar om efter 3 dygn utan upplåsning. [4][5]

Det externa förslaget (Gemini, via John 2026-12-09) påstod att GrapheneOS raderar nycklarna vid
skärmlås. Det stämmer inte enligt källorna ovan. Idén är ändå bra, och Apples klass A visar att den går
att bygga.

## Beslut

### 1. Låsklasser per volym

Varje DFS-volym har en **låsklass**. Volymer är billiga i poolen (DFS.md), så en känslig mapp blir en
egen volym. Klassen kan ändras av användaren. Byte till en strängare klass gäller från nästa låsning.

| Klass | Namn | Nyckeln finns i RAM | Exempel | Motsvarar |
|---|---|---|---|---|
| **L0** | System | Från start. Ingen användardata | Systemkonfiguration, låsskärmens resurser | Android DE, Apple D |
| **L1** | Efter inloggning | Från inloggning till utloggning eller omstart | Program, spel, cache | Apple C, Android CE |
| **L2** | Bara upplåst | Bara när skärmen är upplåst. Kastas vid låsning | Dokument, lösenordsdatabas, foton | Apple A |
| **L3** | Skriv när låst | Bara när upplåst, men nya filer kan **skapas** medan skärmen är låst | Nedladdningar, inkommande post, skärminspelning | Apple B |
| **L4** | Valv | Bara när användaren uttryckligen öppnar volymen. Stängs vid låsning eller manuellt | Det känsligaste. Kan ha ett eget lösenord | – |

Förslag till standardval (bestäms inför v0.8): hemvolymen L1, en förskapad volym för dokument L2. Ett
"strikt läge" gör L2 till standard för all användardata.

### 2. Nyckelhierarkin

ADR-0012 gäller oförändrad: huvudnyckeln packar in volymnycklarna. Det som tillkommer är regler för
hur länge nycklar får finnas i RAM:

1. **Huvudnyckeln finns aldrig kvar i RAM.** Den packas upp vid inloggning, används för att packa upp
   volymnycklarna i L1 och L2, och nollställs direkt. Annars skulle låsning vara meningslös: den som
   läser RAM kunde packa upp L2-nycklarna igen.
2. Därför kräver upplåsning av L2 och L4 att huvudnyckeln packas upp på nytt, med lösenord (Argon2id),
   TPM + PIN eller bärbar nyckel. Ett snabbare sätt (biometri, kort PIN utan TPM) är en öppen fråga och
   får inte försvaga detta.
3. **L3** får ett nyckelpar per volym (ML-KEM-1024 + X25519, hybrid som i CRYPTO.md). Den publika
   nyckeln finns alltid tillgänglig. En fil som skapas medan skärmen är låst får en slumpad filnyckel som
   kapslas in mot den publika nyckeln. Den privata nyckeln är inpackad med volymnyckeln och finns bara
   när volymen är upplåst. Vid upplåsning packas filnycklarna om till volymnyckeln i bakgrunden.
4. **L4** kan ha en egen nyckelplats med eget lösenord, utöver huvudnyckeln. Återställningsnyckeln
   fungerar alltid, för alla klasser (princip 1).

### 3. Låsning steg för steg

Låsning är en sekvens som ägs av sessionstjänsten i användarläge, inte av kärnan (mikrokärna,
[ADR-0003](0003-mikrokarna.md)). Kärnan bidrar med frysning av processer och återkallelse av
capabilities.

1. Låsskärmen visas direkt via säker väg. Låsskärmen kör i en egen domän utan nyckel-capabilities.
2. Efter en kort respittid (förslag: 10 sekunder, 0 i strikt läge) börjar nyckelutkastningen.
3. Program med öppna capabilities till en L2-volym hanteras enligt sin inställning: **frys** (standard,
   programmet märker inget när det tinas), **neka** (I/O ger felet "låst", för program som klarar det),
   eller **avsluta** (strikt läge).
4. Pågående I/O mot volymen får bli klar (med tidsgräns), och smutsiga block skrivs ner och bekräftas
   (txg) medan nyckeln finns kvar.
5. Volymens sidor i cachen töms och nollställs.
6. Volymnyckeln, transaktionsundernycklar och expanderade AES-rundnycklar nollställs i DFS och i
   nyckeltjänsten. Volymens capabilities återkallas (I5).
7. `lock status` (och `crypto status`) visar vilka volymer som är låsta och sedan när.

Vid upplåsning körs stegen baklänges. Viloläge (suspend) räknas som låsning. En vilolägesavbild på
disk (hibernation) får aldrig innehålla nycklar för L2 till L4.

### 4. Tillbaka till kallt läge

En inställning för **automatisk utloggning eller omstart efter inaktivitet** (förslag: av som standard
på stationära datorer, på i strikt läge) för även L1 tillbaka till läget före inloggning. En
**nödlåsning** (kortkommando) låser L1 till L4 direkt.

## Alternativ som övervägdes

- **Lås per fil eller katalog** (som Apple och Android): mer finkornigt, men DFS har nycklar per
  volym, och volymer är redan billiga. Per katalog är en öppen fråga för senare.
- **Bara skärmlås utan nyckelutkastning:** avvisat. Skyddar bara så länge kärnan och låsskärmen inte har
  någon bugg.
- **Kasta alla nycklar vid varje låsning (ingen L1):** avvisat som standard. Bakgrundsarbete som
  nedladdningar och uppdateringar skulle sluta fungera. Finns som strikt läge.
- **Monolitisk kärna med låslogiken i kärnan** (det externa förslaget): avvisat, ADR-0003 gäller.

## Konsekvenser och accepterade nackdelar

Skyddet har gränser. De står här och i SECURITY_MODEL.md (D5):

- **Data som ett program redan har läst finns kvar i programmets minne.** Ett fruset program bär sin
  klartext med sig. Bara "avsluta" (eller en framtida krypterad utväxling av frusna program) tar bort
  den. Det här är den största skillnaden mot vad det externa förslaget lovade.
- **Medan skärmen är upplåst** skyddar låsklasser ingenting. Kod som kör som användaren kan läsa det
  användaren kan läsa.
- Skydd mot DMA-angrepp (Thunderbolt, PCIe) förutsätter IOMMU (v0.6). Skydd mot kylda minnen
  förutsätter minneskryptering (SME/TME), som inte finns än.
- Nollställning måste överleva kompilatorn (`zeroize`, volatila skrivningar) och täcka kopior i
  stackar, register och AES-rundnycklar. Det ska testas, inte antas.
- Program kan bete sig oväntat när de fryses. Nätverkssessioner (t.ex. onlinespel) bryts när de varit
  frusna en stund.
- Upplåsning tar ungefär en sekund extra (Argon2id) när huvudnyckeln måste packas upp igen.

## Källor

1. Apple Platform Security, "Data Protection classes", https://support.apple.com/guide/security/secb010e978a/web
2. Android Open Source Project, "File-based encryption", https://source.android.com/docs/security/features/encryption/file-based
3. "GrapheneOS: protecting your locked device from data extraction", https://dev.to/onsen/grapheneos-protecting-your-locked-device-from-data-extraction-1bj1 (sekundärkälla)
4. TechCrunch (nov 2024), https://techcrunch.com/2024/11/14/new-apple-security-feature-reboots-iphones-after-3-days-researchers-confirm/
5. 9to5Google (apr 2025), https://9to5google.com/2025/04/14/android-auto-restart-security/

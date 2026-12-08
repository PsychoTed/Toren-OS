# Arkitektur: säkerhet, kryptering, minne och lagring

Status: förslag, 2026-12-08 (rev. 2: kryptoavsnittet uppdaterat efter NSA:s besked 2 dec 2026 och anpassat till CNSA 2.0). Hör ihop med `docs/DESIGN.md` (lägg filen bredvid den i `os/docs/`).
**Läge i v0.2:** minneshanteringen i avsnitt 2 är påbörjad (se `docs/MEMORY.md`): buddy-allokator,
egna sidtabeller med W^X, KASLR, skyddssidor, nollställning, heap och avbrott. Allt kör fortfarande
i ring 0 utan processer, så det finns **ännu ingen skyddsgräns mellan program**. Resten av dokumentet
beskriver vart vi ska, inte var vi är.

---

## 0. Sammanfattning: besluten

| Område | Beslut | Varför |
|---|---|---|
| Diskkryptering | Symmetrisk AEAD (AES-256-GCM, XChaCha20-Poly1305 som reserv), nyckel via Argon2id + 24-ords återställningsnyckel | Symmetrisk kryptering med 256-bitarsnycklar är inte hotad av kvantdatorer på något praktiskt sätt. Inget publikt nyckelsystem i kedjan = inget kvantproblem. |
| Signaturer, boot-kedja och rotnycklar | **LMS** (hashbaserad, SP 800-208, godkänd i CNSA 2.0 för firmware/mjukvara). Krav från dag ett | Vilar bara på hashfunktioner. NSA pekar ut firmware-signaturer och hårdvarurötter som det svåraste att byta senare. |
| Signaturer, uppdateringar och paket | Hybrid **ML-DSA-87 + Ed25519**, båda måste stämma. Krav från dag ett | CNSA 2.0-nivå, plus billig försäkring om gitter faller. |
| Nyckelutväxling | ML-KEM-1024 + X25519 i egna protokoll. TLS: X25519MLKEM768 som golv (RFC 10024) | Skyddar mot "spara nu, dekryptera sen". |
| Hash | SHA-384/512 för allt säkerhetskritiskt | CNSA 2.0. |
| Krypto-agilitet | **Krav.** Algoritm-ID + version i varje format, plats för stora PQ-objekt, flera signaturer per objekt, nyckelbyte i bakgrunden, `crypto status` | NSA (dec 2026): okända svagheter i "vissa system". Försvaret mot det okända är att kunna byta snabbt. |
| Minne | Fysiska minnet som pooler med egenskaper (som Vulkans minnestyper), buddy-allokator för sidor, slab för kärnobjekt, delade sidor som capabilities | Fungerar lika för Pi 5 (delat minne), bärbara med integrerad GPU och stationära med separat VRAM. |
| Kärnmodell | Mikrokärna: schemaläggning, minne, IPC, capabilities och avbrottsroutning i kärnan. Drivrutiner, filsystem, nätverk, grafik i användarläge | De flesta verkliga intrång på kärnnivå går via drivrutiner (se avsnitt 4). |
| Lagring | En pool per disk, volymer (datasets) inuti med kvoter. Inga fasta partitioner för användaren | Ändra storlek blir att ändra en siffra, inte flytta data. |
| Filsystem | Eget CoW-filsystem, RedoxFS (MIT, Rust) som studiematerial/startpunkt. Inte ZFS, btrfs, bcachefs eller ReFS (se 3.2) | Licens, språk och mognad. |
| Systemvolym | Skrivskyddad, verifierad med Merkle-träd, A/B-uppdateringar med automatisk återgång | Som Android/ChromeOS: ett angrepp överlever inte en omstart. |
| Licens för Disruption OS | **Beslutat 2026-12-08: MIT OR Apache-2.0** (dubbellicens, som Rust) | "Sharing is caring". Vi kan använda RedoxFS, rustls och RustCrypto fritt. Se 3.3. |

---

## 1. Kryptering och kvantdatorer

### 1.1 Faktakoll först (uppdaterad efter NSA:s besked 2 december 2026)

John skrev att "man har hittat svagheter i dagens system". Första versionen av det här dokumentet
sade att inga nya svagheter hittats i dagens system. **Det var fel, eller i alla fall för säkert
formulerat.** Läget med källor:

- **NSA, 2 december 2026:** NSA råder ägare av nationella säkerhetssystem att gå över till
  kvantsäker kryptografi *omedelbart*. Skälet är dels "harvest now, decrypt later", dels att
  ledande AI-företag har informerat USA:s regering om upptäckter som påverkar säkerheten i "vissa
  kryptografiska system som används i dag". NSA skiljer uttryckligen det hotet från det kända
  kvanthotet. [21]
- **Vad vi inte vet:** NSA säger inte vilka system eller algoritmer det gäller, eller om det gäller
  klassisk krypto (RSA, ECC) eller de nya PQ-algoritmerna. Det offentliga material som finns är
  Anthropics artiklar från 30 november (nedan), men vi kan inte veta om det är allt. Ärligt läge:
  en trovärdig källa säger att något finns, ingen offentlig källa säger exakt vad.
- **Anthropic, 30 november 2026:** en intern Claude-modell hittade en ny *kvantalgoritm* mot
  strukturerade gitter (Module-LWE), alltså matematiken bakom ML-KEM och ML-DSA. Den är
  "galaktisk": kostnaden mot ML-KEM-512 uppskattas till långt över 2^1000 operationer, mycket
  sämre än redan kända attacker, och ingen nyckel i bruk blir svagare. Men 21 kryptografer (CIRG,
  bl.a. en av ML-KEM:s konstruktörer) räknar med att attacken förbättras, och Anthropic säger att
  resultaten sänker förtroendet för strukturerade gitter på lång sikt. [3][4]
- **RSA och elliptiska kurvor mot kvantdatorer:** sårbarheten har varit känd sedan 1994 (Shors
  algoritm). Google (Gidney, maj 2025) uppskattar att RSA-2048 kan knäckas med under en miljon brusiga
  qubits på ungefär en vecka, ned från 20 miljoner 2019. Dagens maskiner har ungefär 100 till 1 000
  qubits med användbar felnivå. [1]
- **"Harvest now, decrypt later":** trafik som spelas in i dag kan dekrypteras senare. Data som ska
  vara hemlig i 10+ år behöver kvantsäker nyckelutväxling redan nu.
- **NIST:s tidsplan** (NIST IR 8547, slutlig 27 oktober 2026): RSA, ECDSA, EdDSA, ECDH m.fl. är
  *deprecated* efter 2030 och *förbjudna* efter 2035. [2]
- En preprint av Luo (april–maj 2026) som påstod sig knäcka ML-KEM har allvarliga fel enligt
  granskare. [5]
- **Implementationsfel är fortfarande den mest konkreta risken:** KyberSlash (2024) krävde patchar i
  de flesta Kyber/ML-KEM-bibliotek. [6]

Slutsats: du hade mer rätt än jag först skrev. Gå över nu, inte för att RSA knäcks i dag, utan för
att (1) inspelad trafik och långlivade signaturnycklar är exponerade redan nu, och (2) både NSA och
de offentliga resultaten säger att vi inte kan lita på att *någon enskild* algoritmfamilj håller.
Svaret på okända svagheter är inte att gissa rätt algoritm, utan att **blanda familjer** (gitter +
hash + klassiskt) och att **kunna byta snabbt**.

### 1.2 Standarderna och CNSA 2.0

NSA:s krav för nationella säkerhetssystem heter CNSA 2.0. Vi är inte bundna av det, men det är den
strängaste offentliga profilen och ett bra golv. [22][23]

| Syfte | CNSA 2.0 | Vårt val |
|---|---|---|
| Symmetrisk kryptering | AES-256 | AES-256-GCM (XChaCha20-Poly1305 som reserv där AES-hårdvara saknas) |
| Hash | SHA-384 eller SHA-512 | SHA-384/512 för allt säkerhetskritiskt. BLAKE3 bara för icke-säkerhetskritiska checksummor |
| Nyckelutväxling | ML-KEM-1024 (FIPS 203) | ML-KEM-1024 + X25519 i egna protokoll. TLS: X25519MLKEM768 som golv, SecP384r1MLKEM1024 där det går (RFC 10024) [8] |
| Signaturer allmänt | ML-DSA-87 (FIPS 204) | ML-DSA-87 + Ed25519 (hybrid) för uppdateringar, paket och program |
| Firmware- och mjukvarusignering | LMS eller XMSS (NIST SP 800-208), hashbaserade | **LMS** för boot-kedjan och rotnycklar |
| Ej godkänt i CNSA 2.0 | SLH-DSA (FIPS 205) | Används inte (ändrat från första versionen) |
| Reserv | HQC (utvald mars 2025, FIPS på gång) [7] | Plats reserverad i formaten om gitter faller |

**Om hybrid:** NSA kräver inte hybrid och ser det som ett mellansteg som ökar komplexiteten, men
förbjuder det inte. [23] NIST/IETF (RFC 10024), CIRG och t.ex. Bernstein förordar hybrid som
försäkring. [3][6][8] Vi väljer hybrid för signaturer och nyckelutväxling, eftersom NSA:s eget besked
(okända svagheter i "vissa system") är ett argument *för* att inte lägga alla ägg i en korg.
Kostnaden är några kilobyte och mikrosekunder per signatur.

CNSA 2.0:s tidsplan för mjukvaru- och firmwaresignering: föredras redan från 2025, *enbart* CNSA 2.0
senast 2030. [23]

### 1.3 Vad det betyder för Disruption OS

**Diskkryptering behöver ingen kvantkrypto.** Disken krypteras symmetriskt. Grovers algoritm
halverar i bästa fall säkerhetsnivån, så 256-bitarsnycklar räcker. Problemet finns där det finns
*publik* nyckelkryptografi: signaturer, nätverk och utbyte av nycklar mellan enheter.

**Krav från dag ett (inga undantag, ingen "klassisk först, PQ sen"-fas):**

1. **Boot-kedja och rotnycklar signeras med LMS** (SHA-256/192, som CNSA 2.0 rekommenderar).
   Hashbaserat betyder att säkerheten bara vilar på hashfunktionen, inte på gitter eller RSA. LMS är
   *tillståndsbaserat*: varje engångsnyckel får användas exakt en gång, annars går nyckeln att
   förfalska. Därför används LMS bara för sällsynta signaturer (rotnyckel, kärna, boot-komponenter),
   från en enda offline-signeringsmaskin med räknare som aldrig får backas (aldrig återställas från
   backup).
2. **Uppdateringar, paket och program:** ML-DSA-87 + Ed25519, båda måste stämma. Signeringsnycklarna är
   i sin tur signerade av LMS-rotnyckeln.
3. **Det första vi någonsin signerar** (kärnan i verifierad boot, v0.9 i färdplanen) använder redan
   detta. Det finns aldrig en version av Disruption OS som litar på enbart RSA/ECC.
4. **Disk:** AES-256-GCM (AES-NI på x86, ARMv8 Crypto Extensions på Pi 5:s Cortex-A76). AEAD i stället
   för AES-XTS, se 3.4. Lösenord via Argon2id. 24-ords återställningsnyckel = 256 bitar entropi.
5. **Skriv aldrig egna primitiver.** Granskade bibliotek (RustCrypto, aws-lc-rs) och tidskonstant kod.

**Krypto-agilitet (krav, inte önskemål):**

NSA trycker på att system ska ha processorkraft, minne och utrymme för framtida algoritmbyten. [21]
Konkret för oss:

- **Algoritm-ID + version** först i varje krypterat block, nyckelpaket, signatur och
  uppdateringsmanifest. Byte till HQC eller en ny signatur = ny version, inte nytt format.
- **Utrymme:** formaten dimensioneras för stora PQ-objekt. ML-DSA-87 har publika nycklar på 2 592 byte
  och signaturer på 4 627 byte, ML-KEM-1024 chiffertext 1 568 byte (FIPS 203/204). Reservera med
  marginal (t.ex. 16 KiB per signaturfält i boot-formatet), annars blir nästa byte ett formatbyte.
- **Flera signaturer per objekt:** ett manifest kan bära en lista av signaturer. Under ett byte
  signeras med både gammal och ny algoritm, sedan pensioneras den gamla.
- **Byt nycklar och kryptera om i bakgrunden:** volymnycklar kan bytas medan systemet kör, block
  krypteras om när de ändå skrivs (CoW gör det naturligt) plus en bakgrundsjobb för resten.
- **Inventering:** kommandot `crypto status` listar varje algoritm och nyckel som används (disk,
  boot, uppdateringar, nätverk). Det är NSA:s första steg, och det är lätt för oss eftersom vi börjar
  från noll.
- **Återkallelse inbyggd:** en uppdatering ska kunna förbjuda en algoritm. Systemet vägrar då att
  lita på något som bara är signerat med den.

**Hårdvarurötter, det svåraste enligt NSA, och utanför vår kontroll:**

- Pi 5:s egen secure boot använder en RSA-2048-nyckel i OTP. [19] x86-datorers UEFI Secure Boot
  bygger på RSA-2048-nycklar från tillverkare och Microsoft. Inget av det kan vi byta.
- Det vi gör: vår kedja tar över så tidigt som möjligt och verifierar allt därefter med LMS. Firmwarens
  RSA-steg blir den svaga länken, och dokumentationen ska säga det rakt ut.


---

## 2. Minneshantering

### 2.1 Hur hårdvaran faktiskt ser ut

Din gissning stämmer:

- **Raspberry Pi 5:** GPU:n (VideoCore VII) har inget eget minne. CPU och GPU delar samma LPDDR4X.
  Linux reserverar ett sammanhängande område (CMA) för bildskärm och kamera.
- **Bärbara och billiga stationära x86 med integrerad grafik (Intel, AMD APU):** samma sak, delat minne.
- **Apple Silicon:** delat minne ("unified memory").
- **Stationära med grafikkort:** separat VRAM över PCIe. CPU når det bara genom ett fönster (BAR),
  och kopiering sker med DMA.

### 2.2 Design: minnespooler med egenskaper

I stället för att hårdkoda "RAM" och "VRAM" beskriver kärnan varje minnesområde med egenskaper,
samma idé som Vulkans *memory heaps/types*:

```
Pool { id, storlek, närhet (CPU / enhet X / NUMA-nod),
       cpu_synlig, enhetslokal, sammanhängande, koherent, cachebar }
```

- Pi 5: en pool, både CPU-synlig och GPU-lokal. Plus en reserverad sammanhängande del för bildskärm.
- x86 med grafikkort: systempool + VRAM-pool (enhetslokal, delvis CPU-synlig via BAR).
- Program och drivrutiner frågar efter *egenskaper* ("CPU-synlig, GPU-läsbar"), inte efter typ av
  hårdvara. Samma kod fungerar då på alla tre.

### 2.3 Effektivitet

- **Allokerare:** fysiska sidor via buddy-allokator (snabb, hanterar 4 KiB till 1 GiB), kärnobjekt via
  slab-cache per CPU (inga lås i normalfallet).
- **Nollkopiering:** att dela minne mellan processer är en capability ("grant"). Bildskärmsbuffert,
  filcache och nätverkspaket kan lämnas vidare utan kopiering. Det är också det som gör en mikrokärna
  snabb nog (2.5).
- **Stora sidor** (2 MiB) för kärnan och stora buffertar, färre TLB-missar.
- **Ingen `fork()` i eget API.** `spawn()` i stället. `fork` tvingar fram överbokning av minne och
  OOM-killer. Linux-lagret emulerar `fork` senare.
- **Strikt minnesbokföring som standard:** ett program som får minne har fått det på riktigt. Inget
  slumpmässigt dödat program när minnet tar slut. Nackdelen är att lite mer minne reserveras än som
  används. Jag tycker att det är värt det, men det är ett val.
- **Komprimerat minne i stället för swap på SD-kort** (som zram). SD-kort tål få skrivningar.
- **Signal om minnestryck** till program så att de kan släppa cachar innan något måste dödas.

### 2.4 Säkerhet i minnet

- W^X överallt, även i kärnan, från första egna sidtabellen (v0.2).
- KASLR och ASLR, skyddssidor runt stackar.
- **Nollställ sidor innan de återanvänds** så att data inte läcker mellan processer.
- x86: SMEP/SMAP (kärnan kan inte köra eller läsa användarminne av misstag), CET skuggstack där det finns.
- ARM: PAN/PXN. Obs: Cortex-A76 i Pi 5 är ARMv8.2 och saknar pekarautentisering (PAC), BTI och MTE.
  Det är en begränsning i hårdvaran som vi inte kan ändra.
- Rust tar bort den största buggklassen: ungefär 70 % av allvarliga säkerhetsbuggar i Chromium (och
  enligt Microsoft i deras produkter) är minnesfel. [9] Men `unsafe` behövs i kärnan. Regel: `unsafe`
  bara i små, granskade moduler, `#![forbid(unsafe_code)]` i allt annat.

### 2.5 Ärligt om grafik

En drivrutin för ett modernt grafikkort är bland det största som finns i ett OS. Realistisk väg:
ramminne (finns i dag) → virtio-gpu i QEMU → V3D på Pi 5 (öppen dokumentation och öppen Mesa-drivrutin
finns, ett plus för Pi). AMD/NVIDIA kommer långt senare, möjligen via Linux-lagret.

---

## 3. Lagring och filsystem

### 3.1 "Dynamiska partitioner": lös det med pooler, inte partitioner

Att flytta partitionsgränser är långsamt och riskabelt. Moderna system (ZFS datasets, btrfs subvolumes,
APFS containers) löser det annorlunda, och det föreslår jag:

- **Disken har en partition** (plus EFI/boot). Inuti den finns en **pool**.
- Poolen innehåller **volymer** (system, hem, program, användare X). De har ingen fast storlek, bara
  kvot (max) och reservation (min). "Ändra storlek" = ändra en siffra, direkt, utan att flytta data.
- Skapa och ta bort volymer är omedelbart.
- Poolen kan växa (ny disk eller större disk) och ska **kunna krympa och tömma en disk**. Det är ZFS:s
  svaga punkt, så det ska finnas i designen från början.
- Varje volym har egen krypteringsnyckel, egen ögonblicksbild-historik och egna inställningar
  (komprimering, CoW av/på).

### 3.2 Jämförelse av befintliga filsystem

| Filsystem | Licens | Styrkor | Varför inte rakt av |
|---|---|---|---|
| ZFS (OpenZFS) | CDDL | Mest beprövat: checksummor, snapshots, kryptering, send/receive | Skrivet i C, enormt, byggt för Unix-kärnor. CDDL fungerar i ett icke-GPL-OS (FreeBSD gör så) men vi skulle bära med oss en miljon rader osäker C-kod. Svårt att krympa poolen. Krypteringen visar volymnamn och storlekar okrypterat. |
| btrfs | GPL-2.0 | Subvolymer, snapshots, flexibel | GPL: koden kan inte lånas utan att hela kärnan blir GPL. RAID5/6 avråds fortfarande av utvecklarna. [10] |
| bcachefs | GPL-2.0 | Modern design, kryptering inbyggd | GPL. Plockades ur Linux 6.18 och lever nu som extern modul. Ingen stabil grund att låna från. [11] |
| ReFS (Microsoft) | **Proprietär, inte öppen källkod** | Checksummor, block-kloning, stora volymer. Boot från ReFS finns i Windows Server Insider sedan februari 2026 | Ingen fullständig publicerad specifikation, bara läsande tredjepartsdrivrutiner. Går inte att använda. [12][13] |
| APFS (Apple) | Proprietär | Containers med delat utrymme, snabba snapshots | Stängd. Bra förebild för poolmodellen. |
| ext4 / XFS | GPL | Snabba, stabila | Inte CoW, inga snapshots. |
| RedoxFS | **MIT, Rust** | CoW, checksummor, transparent kryptering, skrivet för en mikrokärna | Mindre beprövat, snapshots och pooler saknas. Men licens och språk passar perfekt. [14] |

### 3.3 Rekommendation

**Eget filsystem ("DFS"), med RedoxFS som studiematerial och möjlig startpunkt.** Designen lånar
idéer (inte kod) från ZFS, bcachefs och APFS. Fram till v1.0 kan formatet på disk ändras fritt.

**Licens (beslutat 2026-12-08): MIT OR Apache-2.0**, samma dubbellicens som Rust själv. Det gör att
vi fritt kan använda RedoxFS, rustls och RustCrypto, och att andra kan använda vår kod. Baksidan:
GPL-kod (btrfs, bcachefs, Linux-drivrutiner) får inte kopieras in, bara studeras som idéer.

### 3.4 Säkerhet i filsystemet

- **Autentiserad kryptering per block:** AES-GCM med nonce och MAC lagrade i blockpekaren (så gör ZFS).
  AES-XTS (BitLocker, LUKS) krypterar men upptäcker inte om någon ändrat på disken. Med MAC i ett
  Merkle-träd upptäcks varje manipulation, även av en "evil maid".
- **Kryptera även metadata:** filnamn, storlekar och volymnamn.
- **Nyckelhierarki:** lösenord och återställningsnyckel låser upp en huvudnyckel som låser upp
  volymnycklar. Byta lösenord = kryptera om en liten nyckel, inte hela disken.
- **Krypto-radering:** på SSD går det inte att säkert radera data (slitageutjämning flyttar block).
  Att förstöra en volyms nyckel raderar volymen på riktigt.
- **Ransomware-skydd:** ögonblicksbilder kan bara tas bort av en systemtjänst med egen capability,
  med fördröjning (t.ex. 7 dagar) och bekräftelse via säker väg. Ett program som blivit kapat kan
  kryptera filer men inte radera historiken.
- **Ögonblicksbilder är inte backup.** De dör med disken. Inbyggd krypterad `send/receive` till extern
  disk eller annan maskin behövs, och det ska vara lätt.

### 3.5 Hastighet

- CoW blir fragmenterat vid slumpvisa skrivningar (databaser, VM-bilder). Lösning: CoW av per fil eller
  volym, plus en bra allokerare.
- **Avsiktslogg** (som ZFS:s ZIL) så att `fsync` blir snabb.
- **Komprimering** (LZ4 som standard, zstd valbart) gör det ofta *snabbare* eftersom mindre data skrivs.
- **Asynkront I/O-API från början** (köer i delat minne, som io_uring). NVMe har många köer, det ska
  API:et kunna utnyttja.
- **Cache** för läsning (ARC-liknande), sidcache delad med program via minnes-capabilities.

### 3.6 Indexering

Två nivåer, och de ska inte blandas:

1. **Filsystemets egna uppslag** (sökväg → fil) går redan via B-träd och är snabbt. Där behövs inget extra.
2. **Sökindex** (innehåll, taggar, "alla bilder från juni") är en tjänst i användarläge, som Spotlight.
   - Filsystemet för en **ändringsjournal** (som NTFS USN) så att indexeraren aldrig behöver skanna om.
   - **Indexet för en krypterad volym lagras i samma volym.** Annars läcker indexet det som krypteringen
     skyddar.
   - **Filtolkarna körs i sandlåda.** Indexerare som öppnar alla filer och tolkar bilder och PDF:er är
     en klassisk angreppsyta (samma idé som LogoFAIL nedan).
   - Indexet ser bara det som användaren gett det capability till.

### 3.7 Saker du inte nämnde

- **Strömavbrott:** CoW med atomisk rotuppdatering ger alltid ett konsistent tillstånd. Testa med
  avsiktliga avbrott i QEMU.
- **Skrubbning:** läs och verifiera allt periodiskt, laga från spegel om det finns.
- **TRIM** på krypterad disk visar vilka block som är lediga. Accepterat läckage, men dokumentera det.
- **SD-kort på Pi 5:** långsamt och slits. Rekommendera NVMe via PCIe-kortet.
- **Case-insensitiva filnamn och NFC** (redan beslutat i DESIGN.md) måste in i formatet från början.

---

## 4. Hotmodell och försvar i lager

### 4.1 Vilka skyddar vi mot

| Angripare | Exempel | Inom räckhåll? |
|---|---|---|
| Fjärrangripare via nätverk | Mask, exploit i nätverksstacken | Ja |
| Skadligt eller kapat program | Nedladdad fil, kapad webbläsare | Ja |
| Buggig eller skadlig drivrutin | BYOVD, CrowdStrike | Ja, med mikrokärna |
| Stöld av dator | Förlorad laptop | Ja, med diskkryptering |
| "Evil maid" (kort fysisk åtkomst) | Manipulerad bootloader | Delvis: upptäcka ja, förhindra beror på hårdvaran |
| Firmware/leveranskedja | UEFI-rootkit, bakdörr i beroende | Mest **utanför** vår kontroll |
| Stat med hårdvaruimplantat eller labb | Ändrade chip, avlyssning | **Utanför** |

### 4.2 Lärdomar från verkligheten

| Händelse | Vad hände | Lärdom för oss |
|---|---|---|
| Klassiska kärn-rootkits, BYOVD (pågår) | Angripare installerar en *legitimt signerad* men sårbar drivrutin och använder den för att stänga av antivirus från ring 0. [15] | En signatur betyder inte att koden är säker. Drivrutiner hör inte hemma i kärnan. |
| CrowdStrike, juli 2024 | En felaktig innehållsuppdatering till en kärndrivrutin kraschade ca 8,5 miljoner Windows-datorer. [16] | Tredjepartskod i ring 0 = en bugg tar ned hela maskinen. Stegvis utrullning och automatisk återgång. |
| BlackLotus, 2023 | UEFI-bootkit som kringgick Secure Boot på fullt patchade Windows 11 genom att ladda en *gammal, sårbar men fortfarande signerad* bootloader. [17] | Återkallelse och anti-rollback måste finnas från dag ett. |
| LogoFAIL, 2023 | Bildtolkare i UEFI-firmware (logotypen vid start) gick att utnyttja och kringgick Secure Boot. [18] | Tolka aldrig opålitliga data i privilegierat läge. Firmware är angreppsyta vi inte styr. |
| PKfail, 2024 | Många tillverkare levererade firmware med testnycklar ("DO NOT TRUST") som Secure Boot-rot. | Secure Boot är aldrig bättre än tillverkarens nyckelhantering. Utanför vår kontroll. |
| CosmicStrand, MoonBounce (2022) | Rootkits i moderkortets SPI-flash, överlever ominstallation och diskbyte. | Ett OS kan inte skydda firmware som redan är kapad. Mätt boot kan *upptäcka* det. |
| xz-utils, 2024 (CVE-2024-3094) | Bakdörr inplanterad i ett komprimeringsbibliotek under flera år av en "hjälpsam" bidragsgivare. | Få beroenden, reproducerbara byggen, `cargo vet`/`cargo audit`. |
| Spectre/Meltdown, 2018– | CPU:n själv läcker data mellan processer. | Delvis utanför vår kontroll. Mikrokod-uppdateringar och kända motåtgärder (kostar prestanda). |
| Thunderbolt-DMA (Thunderspy m.fl.) | Fysisk enhet läser minnet via DMA. | IOMMU på från början, ingen DMA innan drivrutinen fått tillstånd. |
| Ransomware | Krypterar eller raderar data och backuper. | Skyddade ögonblicksbilder (3.4) och extern backup. |

### 4.3 Lagren, från hårdvara till användare

**Lager 0, hårdvara och firmware (mestadels utanför vår kontroll).**
Det vi *kan* göra:
- Stödja Secure Boot med **användarens egna nycklar** (som GrapheneOS låser Pixel med egen nyckel).
  Passar "din data är din": inte Microsofts eller vår nyckel, utan din.
- Mätt boot med TPM 2.0 på x86: varje steg mäts, och diskens nyckel släpps bara om mätningarna stämmer.
  En kapad firmware ger då fel mätning och disken låses inte upp automatiskt (då krävs
  återställningsnyckeln). Det *upptäcker* angrepp, det *förhindrar* dem inte.
- Pi 5: har ingen TPM. Secure boot finns via en RSA-2048-nyckel i OTP-minnet (engångsbränd, går inte att
  ångra) som verifierar bootloader och kärnbild. [19] Det är Raspberry Pis kedja och RSA, alltså inte
  kvantsäkert och inget vi kan byta. Varna användaren tydligt innan något bränns.

Det vi *inte* kan göra: skydda BIOS/UEFI mot skrivning (det sätter firmware själv innan OS:et
startar), laga firmware-buggar, eller lita på tillverkarens nycklar.

**Lager 1, bootkedja.**
- Limine kan verifiera kärnans hash, men Limine själv måste signeras med användarens nyckel för att
  kedjan ska hålla.
- Kärna och boot-komponenter signeras med LMS, systemvolymens rot-hash likaså. Uppdateringar med ML-DSA-87 + Ed25519.
- **Systemvolymen är skrivskyddad och verifieras med ett Merkle-träd av SHA-384-hashar** (som dm-verity i Android och
  ChromeOS). En ändrad bit = vägrar läsa. Skadlig kod kan inte bo kvar i systemet efter omstart.
- **A/B-platser:** uppdatering skrivs till den inaktiva platsen. Startar den inte tre gånger,
  automatisk återgång.
- **Anti-rollback:** versionsräknare (i TPM eller på krypterad volym) stoppar BlackLotus-tricket med gamla
  sårbara versioner.

**Lager 2, kärnan.**
- Mikrokärna. Ärligt om kostnaden: fler kontextbyten och mer komplex drivrutinsdesign. seL4 och QNX visar
  att IPC kan vara snabb nog, och Redox går samma väg. Med delat minne och asynkrona köer (2.3, 3.5) blir
  overheaden liten för det mesta. Grafik är det svåraste fallet.
- Inga laddbara moduler i ring 0. Aldrig. Det är den viktigaste regeln i hela dokumentet.
- W^X, KASLR, SMEP/SMAP/PAN, `unsafe` bara i granskade moduler.

**Lager 3, drivrutiner i användarläge.**
- En drivrutin får tre capabilities: sina MMIO-register, sina avbrott och DMA-åtkomst *begränsad av
  IOMMU* till sina egna buffertar.
- IOMMU: Intel VT-d och AMD-Vi på x86 (QEMU kan emulera `intel-iommu`). Pi 5 har IOMMU-enheter, men stödet
  i Linux kom först 2026 och täcker främst bildskärmen. [20] Räkna med svagare DMA-skydd på Pi 5.
- Kraschar en drivrutin startas den om, maskinen lever vidare.

**Lager 4, systemtjänster** (filsystem, nätverk, sökindex, fönsterhantering): egna processer, bara de
capabilities de behöver.

**Lager 5, program.**
- Inget program får något som standard (redan beslutat).
- **Fil-väljaren är behörigheten** ("powerbox"): användaren väljer en fil i systemets dialog, programmet får
  capability till just den filen. Som Flatpak-portaler och macOS sandlåda.
- Behörigheter kan dras tillbaka, och användaren ser vem som har vad.
- **Säker väg** (som Ctrl+Alt+Del i Windows NT): en tangentkombination som bara systemet kan fånga.
  Lösenordsfrågor för admin-åtgärder visas där, så ett program inte kan visa en falsk lösenordsruta.

**Lager 6, användare.** Egna konton med egna krypteringsnycklar. Ingen root. Admin-åtgärder är en
capability som ges tillfälligt via den säkra vägen.

**Lager 7, uppdatering och återställning.** Signerade uppdateringar, A/B, skyddade ögonblicksbilder,
återställningsläge från verifierad skrivskyddad bild.

### 4.4 "Din data är din även efter intrång": vad det kan och inte kan betyda

Här måste vi vara ärliga mot användarna:

- **Integritet och tillgänglighet: ja, återställbart.** Med skyddade ögonblicksbilder och verifierad
  systemvolym kan man alltid rulla tillbaka till före intrånget.
- **Sekretess efter läckage: nej.** Om skadlig kod kör som användaren medan disken är upplåst, kan den läsa
  det användaren kan läsa. Kryptering skyddar data i vila, inte data som redan är öppen.
- Det som *begränsar* skadan: capabilities (ett kapat program ser bara sina egna filer), och volymer som
  låses separat (ett "valv" som bara är öppet när det används).

### 4.5 Utanför ett OS:s kontroll (sammanfattning)

- Firmware/BIOS/UEFI-buggar och firmware-rootkits (vi kan upptäcka, inte förhindra).
- Tillverkarens nycklar för Secure Boot (PKfail).
- Raspberry Pis bootkedja och dess RSA-2048-nyckel.
- CPU-buggar (Spectre m.fl.) och mikrokod.
- Stängd firmware i GPU, Wi-Fi, SSD-kontroller och Intel ME/AMD PSP.
- Fysiska labbangrepp och hårdvaruimplantat.
- Användaren som ger bort sin återställningsnyckel.

---

## 5. Ordning för v0.2 och framåt

Ändrad jämfört med färdplanen i DESIGN.md: säkerhetsgrunden kommer före lagring, och krypto-format
bestäms innan något skrivs till disk.

| Version | Innehåll | Säkerhetsvinst |
|---|---|---|
| 0.2 ✅ | Fysisk minneshanterare (buddy, från Limines minneskarta), egna sidtabeller, heap. Avbrott (APIC, timer, tangentbord) togs med här | W^X, KASLR, skyddssidor, nollställning, SMEP/SMAP/UMIP där CPU:n har dem |
| 0.3 | Flera kärnor (SMP), slab-cachar per CPU, återta bootladdarens minne, x2APIC | |
| 0.4 | Användarläge (ring 3), capability-baserade systemanrop, IPC. Skalet flyttar ut ur kärnan | Första riktiga skyddsgränsen |
| 0.5 | Processer, schemaläggare, delat minne som capability | Isolering mellan program |
| 0.6 | Första drivrutin i användarläge (virtio-blk), IOMMU i QEMU | Drivrutiner kan inte äga maskinen |
| 0.7 | DFS v0: CoW, checksummor, snapshots, pool och volymer | Återställbarhet |
| 0.8 | Kryptering: nyckelhierarki, Argon2id, 24 ord, AEAD per block | Data i vila skyddad |
| 0.9 | Verifierad boot: LMS-signerad kärna, Merkle-verifierad systemvolym, A/B, anti-rollback. PQ från första signaturen | Intrång överlever inte omstart |
| 0.10 | Rhai i skalet, aarch64 i QEMU, sedan Pi 5 | |
| senare | Nätverk med rustls (X25519MLKEM768), sökindex, grafik, Linux-lager | |

Billigt att göra **nu**, redan innan koden finns: krypto-agila format (alg_id + version, plats för PQ-storlekar), regeln "ingen signatur utan PQ", licensfiler (MIT OR Apache-2.0, beslutat),
och regeln "inga laddbara moduler i ring 0".

---

## Källor

1. Google Security Blog, "Tracking the cost of quantum factoring" (maj 2025), https://blog.google/security/tracking-cost-of-quantum-factori/ och Gidney, arXiv:2505.15917, https://arxiv.org/abs/2505.15917
2. CSA Research Note om NIST IR 8547 (slutlig 27 okt 2026), https://labs.cloudsecurityalliance.org/research/csa-research-note-nist-ir8547-pqc-transition-20261030-csa-st/
3. PostQuantum.com, analys av Anthropics gitterartiklar (1 dec 2026), https://postquantum.com/post-quantum/anthropic-lattice-attack-ml-kem/
4. The Hacker News, "Claude AI Finds Quantum Attack on ML-KEM and ML-DSA Math, but It Is Far From Practical" (dec 2026), https://thehackernews.com/2026/12/anthropics-ai-discovers-new-attack-on.html
5. PostQuantum.com, analys av Luos preprint (maj 2026), https://postquantum.com/security-pqc/luo-ml-kem-quantum-attack-analysis/
6. KyberSlash, TCHES 2025, https://tches.iacr.org/index.php/TCHES/article/view/12046 , samt D. J. Bernstein om hybrider (juni 2026), https://blog.cr.yp.to/20260630-risk.html
7. NIST PQC-standardisering, https://csrc.nist.gov/projects/post-quantum-cryptography/post-quantum-cryptography-standardization , HQC: https://csrc.nist.gov/News/2025/hqc-announced-as-a-4th-round-selection
8. RFC 10024, PQ/T Hybrid Key Agreement for TLS 1.3 (aug 2026), https://datatracker.ietf.org/doc/rfc10024/
9. Chromium, Memory safety, https://www.chromium.org/Home/chromium-security/memory-safety/
10. btrfs status, https://btrfs.readthedocs.io/en/latest/Status.html
11. The Register om bcachefs som DKMS (sep 2025), https://www.theregister.com/2025/09/25/bcachefs_dkms_modules/ , Linux 6.18 utan bcachefs: https://linuxiac.com/linux-kernel-6-18-to-ship-without-bcachefs/
12. Wikipedia, ReFS, https://en.wikipedia.org/wiki/ReFS
13. Microsoft, "Announcing ReFS Boot for Windows Server Insiders" (feb 2026), https://techcommunity.microsoft.com/blog/WindowsServerNewsandBestPractices/announcing-refs-boot-for-windows-server-insiders/4496592
14. RedoxFS, https://docs.rs/crate/redoxfs/latest
15. Symantec/Security.com om BYOVD, https://www.security.com/blog-post/byovd-vulnerable-drivers
16. Microsoft om CrowdStrike-avbrottet (juli 2024), https://blogs.microsoft.com/blog/2024/07/20/helping-our-customers-through-the-crowdstrike-outage/
17. ESET, BlackLotus (mars 2023), https://www.welivesecurity.com/2023/03/01/blacklotus-uefi-bootkit-myth-confirmed/ , NSA:s åtgärdsguide: https://media.defense.gov/2023/Jun/22/2003245723/-1/-1/0/CSI_BlackLotus_Mitigation_Guide.PDF
18. LogoFAIL, The Hacker News (dec 2023), https://thehackernews.com/2023/12/logofail-uefi-vulnerabilities-expose.html , översikt av UEFI-angrepp: https://ar5iv.labs.arxiv.org/html/2311.03809
19. Raspberry Pi, Security architecture, https://www.raspberrypi.com/documentation/security/security-architecture.html
20. Phoronix, Raspberry Pi 5 IOMMU-drivrutin, https://www.phoronix.com/news/Raspberry-Pi-5-IOMMU-Driver
21. NSA, "NSA Advises Immediate Transition to Post-Quantum Cryptography to Protect Nation" (2 dec 2026), https://www.nsa.gov/Press-Room/Press-Releases-Statements/Press-Release-View/Article/4662430/nsa-advises-immediate-transition-to-post-quantum-cryptography-to-protect-nation/
22. NSA, CNSA 2.0 FAQ, https://media.defense.gov/2022/Sep/07/2003071836/-1/-1/0/CSI_CNSA_2.0_FAQ_.PDF
23. Entrust, sammanfattning av CNSA 2.0-uppdateringen och NSA:s syn på hybrid (maj 2024), https://www.entrust.com/blog/2024/05/nsa-announces-update-to-commercial-national-security-algorithm-suite-2-0-and-quantum-computing-faq

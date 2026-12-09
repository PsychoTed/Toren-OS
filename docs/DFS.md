# DFS: Disruption File System

Status: design, bygget har börjat. Diskformatet v0 (utkast) är specificerat byte för byte i
[DFS_FORMAT.md](DFS_FORMAT.md) och kodat i `dfs/` (etikett, överblock, blockpekare). Blockenheter och simulerade strömavbrott
finns för testerna (TESTING.md). Resten av
dokumentet är målbild. **DFS utvecklas som ett separat bibliotek** (eget crate, `no_std` + `alloc`, med ett
`std`-läge) som testas på Linux långt innan det integreras i Disruption OS (v0.8 i
[ROADMAP.md](ROADMAP.md)). Då kan miljontals operationer, korrupta block, fulla diskar och
strömavbrott simuleras utan att samtidigt felsöka den egna kärnan, och DFS kan bli användbart som eget
open source-projekt. Kryptografin står i [CRYPTO.md](CRYPTO.md).

## Varför eget filsystem

| Filsystem | Licens | Styrkor | Varför inte rakt av |
|---|---|---|---|
| ZFS (OpenZFS) | CDDL | Mest beprövat: checksummor, snapshots, kryptering, send/receive | Enormt och skrivet i C för Unix-kärnor. Svårt att krympa poolen. Krypteringen visar volymnamn och storlekar okrypterat |
| btrfs | GPL-2.0 | Subvolymer, snapshots | GPL kan inte kopieras in i MIT/Apache-kod. RAID5/6 avråds fortfarande [1] |
| bcachefs | GPL-2.0 | Modern design, inbyggd kryptering | GPL. Plockades ur Linux 6.18, lever som extern modul [2] |
| ReFS | Proprietär | Checksummor, block-kloning | Inte öppen källkod, ingen fullständig specifikation [3][4] |
| APFS | Proprietär | Containers med delat utrymme | Stängd. Förebild för poolmodellen |
| ext4 / XFS | GPL | Snabba, stabila | Inte CoW, inga snapshots |
| RedoxFS | MIT, Rust | CoW, checksummor, kryptering, skrivet för en mikrokärna | Mindre beprövat, snapshots och pooler saknas. Studiematerial och möjlig kodkälla [5] |

DFS lånar idéer (inte GPL-kod) från ZFS, bcachefs och APFS, och får låna kod från RedoxFS (MIT).

**Ärligt om omfattningen:** CoW, pooler, snapshots, autentiserad kryptering, krypterad metadata,
krympning, omkryptering, komprimering, avsiktslogg, asynkron I/O, send/receive och återhämtning efter
strömavbrott är tillsammans ett projekt i storleksordningen av en egen kärna. Därför byggs det i steg
(se nedan), och därför ligger formatet fast från första skrivbara versionen.

## Pool och volymer i stället för partitioner

- Disken har en partition (plus EFI/boot). Inuti finns en **pool**.
- Poolen innehåller **volymer** (system, hem, program, användare X). De har kvot (max) och reservation
  (min), ingen fast storlek. Ändra storlek = ändra en siffra.
- Skapa och ta bort volymer är omedelbart.
- Poolen kan växa och ska **kunna krympa och tömma en disk** (ZFS svaga punkt). Det kräver indirektion
  i blockadresser från början.
- Varje volym har egen nyckel, egna ögonblicksbilder och egna inställningar, däribland
  **filnamnspolicy**.

## Filnamnspolicy per volym

Policyn är en egenskap hos volymen, satt när volymen skapas och lagrad i volymens metadata:

| Volym | Standardpolicy |
|---|---|
| Hemvolym | Bevara skiftläge, jämför skiftlägesokänsligt (Unicode default case folding, språkoberoende), normalisera till NFC |
| Linux-kompatibilitet | Skiftlägeskänslig, inga normaliseringar (byte-exakt, som Linux) |
| Systemvolym | Bestämd av systemet (förslag: skiftlägeskänslig, NFC, bara giltig UTF-8) |
| Utvecklingsvolym | Valbar när den skapas |

Volymen lagrar **vilken Unicode-version och vilka regler** jämförelsen använder. En systemuppdatering
med nyare Unicode får aldrig tyst ändra vilka befintliga namn som räknas som samma. Uppgradering av en
volyms Unicode-version är en uttrycklig åtgärd som först kontrollerar att inga nya kollisioner uppstår.

## Krav på diskformatet från första skrivbara versionen

Även när krypteringen är avstängd under utvecklingen (`alg = none`) ska formatet ha alla fält, så att
filsystemet inte behöver byggas om när kryptering slås på.

**Superblock/överblock** (flera kopior i en ring, som ZFS uberblocks):
formatversion, funktionsflaggor i tre klasser (kompatibla, skrivskyddat kompatibla, inkompatibla, som
ext4), poolens UUID, senaste bekräftade transaktion (txg), pekare till rotträdet, checksumma.

**Autentisering av överblock och metadata: symmetrisk, inte signaturer.** DFS-metadata ändras hela
tiden och skrivs bara av den som har nycklarna, så den autentiseras symmetriskt: AEAD-taggar i
Merkle-trädet, AEAD-skyddade nyckelplatser och en MAC (HMAC-SHA-384) över överblocket med en nyckel ur
nyckelhierarkin. Före upplåsning skyddar en checksumma (SHA-384) mot korruption. Ett asymmetriskt
signerat överblock införs inte utan ett konkret motiverat behov:

- En signatur vars publika nyckel ligger på samma disk bevisar ingenting, eftersom en angripare byter båda.
- Förankras nyckeln i TPM kan disken inte flyttas till en annan dator.
- Signering vid varje skrivning av överblocket kräver att den privata nyckeln finns tillgänglig hela
  tiden, och SLH-DSA-256s är långsam att signera.

SLH-DSA-SHA2-256s + ML-DSA-87 används för **signerade systemartefakter**: kärnbild, systemvolymens
rothash, uppdateringar och kryptopolicy (BOOT.md, CRYPTO.md). Nyckelplatsområdet får ändå gott om
plats (förslag: 64 KiB per kopia), så att fler platser och större PQ-objekt ryms utan nytt format.

**Blockpekare** (varje pekare till ett block):

| Fält | Syfte |
|---|---|
| Fysisk adress (via indirektionstabell) | Möjliggör krympning och flytt |
| Logisk och fysisk storlek | Komprimering |
| `birth_txg` | Transaktion där blocket skrevs |
| `alg_id` för kryptering, komprimering och checksumma | Krypto-agilitet |
| `key_gen` | Vilken generation av volymnyckeln |
| `salt` (192 bitar) | Färskt slumptal per transaktion, se nonce-regeln |
| `nonce` (96 bitar) | Räknare inom transaktionen |
| `tag` (128 bitar) | AEAD-tagg, eller checksumma när kryptering är av |

Taggarna i föräldrapekarna bildar ett **Merkle-träd**: varje manipulation eller förväxling av block
upptäcks vid läsning.

**Transaktioner:** alla ändringar samlas i transaktionsgrupper (txg). En txg är bekräftad först när
överblocket som pekar på den är skrivet och flushat. Skrivordning: data → metadata → flush →
överblock → flush.

## Nonce-regeln (formell)

Invariant D2 i [SECURITY_MODEL.md](SECURITY_MODEL.md): *ett (nyckel, nonce)-par krypterar aldrig två
olika klartexter.* Problemet granskningen pekade på är verkligt: en räknare som sparas på disken
backar när en ögonblicksbild återställs, en volym klonas eller hela diskavbilden återställs från
backup. Då återanvänds nonces, och med AES-GCM är det katastrofalt (autentiseringen kan förfalskas och
klartext läcka).

**Konstruktion:**

1. Varje gång en transaktionsgrupp öppnas dras ett nytt `salt` på 192 bitar från systemets
   kryptografiska slumpgenerator. **Saltet läses aldrig från disk och härleds aldrig från något på disk.**
2. Transaktionens undernyckel är `K_t = HKDF-SHA-384(volymnyckel[key_gen], salt, "DFS-block-v1" ‖ volym-UUID)`.
3. Inom transaktionen är nonce en räknare i RAM som börjar på 0 och ökas för varje krypterat block.
   Den sparas i blockpekaren men läses aldrig tillbaka för att välja nästa nonce.
4. Associerad data (AAD) för varje block: volym-UUID, objekt-ID, logisk blockposition, `key_gen`,
   `alg_id`, `birth_txg`. Ett block som flyttas till en annan plats eller volym går inte att avkryptera.

**Varför det håller:** två krypteringar med samma (nyckel, nonce) kräver samma undernyckel, alltså samma
salt. Salt dras färskt vid varje öppning av en transaktion, oavsett vad disken innehåller, så återställda
ögonblicksbilder, kloner och återställda diskavbilder ger nya salt för alla nya skrivningar. Med 192
bitars salt och högst 2^40 transaktioner under en volyms livstid är sannolikheten för en kollision
ungefär 2^80 / 2^193 ≈ 2^-113. Inom en transaktion är räknaren unik per konstruktion.

**Förutsättningar (skrivs ut, inte göms):**

- Slumpgeneratorn måste vara bra: hårdvaru-RNG (RDRAND/RDSEED på x86, inbyggd RNG på Pi 5) blandad med
  annan entropi. **Saknas tillräcklig entropi vägrar DFS skriva krypterat** hellre än att använda svaga
  salt. v0.2:s TSC-reserv för KASLR räcker inte här.
- **Virtuella maskiner:** återställs en VM från en ögonblicksbild av RAM kan slumpgeneratorns tillstånd
  också vara kopierat. Slumpgeneratorn ska därför få ny entropi från hårdvaran vid varje ny txg, inte
  bara vid start.
- **Återspelning av hela disken:** en angripare som lägger tillbaka en gammal, äkta diskavbild får ett
  äkta gammalt tillstånd. Det upptäcks inte av kryptering. Bara en räknare utanför disken (TPM NV-räknare)
  kan upptäcka det, och den finns inte på Pi 5.

## AES-GCM eller AES-GCM-SIV

| | AES-256-GCM | AES-256-GCM-SIV (RFC 8452) |
|---|---|---|
| Om nonce återanvänds | Katastrofalt: förfalskning möjlig, klartext kan läcka | Läcker bara att samma klartext skrevs två gånger med samma nonce |
| Skrivning | Ett pass | Två pass över datan (långsammare skrivning, ska mätas) |
| Läsning | Ett pass | Ett pass + kontroll |
| Hårdvarustöd | AES-NI/ARMv8 Crypto + PCLMUL/PMULL | Samma |
| Rust | `aes-gcm` (RustCrypto, aws-lc-rs) | `aes-gcm-siv` (RustCrypto) |

**Beslut (preliminärt):** nonce-regeln ovan är det som ger garantin, oavsett algoritm. GCM-SIV ger en
extra säkerhetsmarginal om något i den kedjan går fel (bugg, dålig slump). Därför: **AES-256-GCM-SIV
är förstahandsvalet**, under förutsättning att mätningar i DFS-prototypen visar att skrivprestandan är
acceptabel på målhårdvaran (Pi 5 och en vanlig x86). Annars AES-256-GCM. Där AES-hårdvara saknas:
XChaCha20-Poly1305 (192 bitars nonce). Valet ligger i `alg_id`, så det kan ändras utan nytt format.

## Övrig säkerhet

- **Metadata krypteras också:** filnamn, storlekar, volymnamn.
- **Nyckelhierarki:** se [CRYPTO.md](CRYPTO.md). Byta lösenord packar om en nyckel, inte disken.
- **Nyckelbyte och omkryptering i bakgrunden:** ny `key_gen` används för alla nya skrivningar (CoW gör
  det naturligt), ett bakgrundsjobb skriver om resten. Gamla generationer raderas först när inga block
  använder dem.
- **Krypto-radering:** att förstöra en volyms nycklar gör data oläsbar, **förutsatt att inga kopior av
  nycklarna finns kvar** (gamla nyckelpaket, backuper, minnesdumpar).
- **Ransomware:** ögonblicksbilder kan bara tas bort med en egen capability, med fördröjning (förslag:
  7 dagar) och bekräftelse via säker väg (D4).
- **Ögonblicksbilder är inte backup.** Inbyggd krypterad `send/receive` till extern disk eller annan maskin.

## Redundans

**Grundprincip: kritisk metadata är alltid redundant.** Autentiserad kryptering och checksummor gör att
DFS vägrar lämna ut ett block där en enda bit har ändrats (trasig sektor, bitröta). Det är rätt, men utan
en extra kopia är blocket förlorat, och tappas ett metadatablock kan ett helt träd gå förlorat. Därför:

- Överblock, nyckelplatser och trädens metadata finns alltid i minst två kopior på skilda platser på
  disken, oavsett andra inställningar (jämför ZFS ditto-block [7]).
- Vid läsfel läses nästa kopia, och den trasiga lagas. Skrubbning gör samma sak för allt.
- När ingen kopia finns ska felet ange vilken fil och vilket område som är skadat, så att filen kan
  hämtas från en ögonblicksbild eller backup.
- RAM-fel före krypteringen upptäcks inte: datan autentiseras som den ser ut i minnet.

**Framtida tillval** (inte i första versionen): extra kopior av data på samma disk, spegling till en
annan disk, paritet (t.ex. Reed-Solomon). Kopior på samma disk skyddar inte mot att disken går sönder,
och ingen av dem är backup.

## Återställning utan Disruption OS

Princip 1 kräver att användaren kan läsa sin data även om projektet dör:

- **Formatet och nyckelhierarkin dokumenteras öppet** (det här dokumentet blir en fullständig
  formatspecifikation när formatet fryses för v1).
- **`dfs-recovery`:** fristående program (Rust, `std`) för Linux, Windows och macOS. Läser en volym
  (skrivskyddat) med återställningsnyckeln eller lösenordet och kopierar ut filer till en vanlig katalog.
  Ska vara klart och testat **innan** någon krypterad användardata skapas (före v0.8).
- Testvektorer i repot: små DFS-avbilder med känd nyckel och känt innehåll, som `dfs-recovery` måste
  kunna läsa i varje version.

## Slitage på flash och hårddiskar (avvägningar)

Mål: DFS ska fungera bra på både SSD/NVMe/SD-kort och vanliga hårddiskar, utan att slita ut flash i
onödan. Ärligt om vad CoW kostar:

- **Det vandrande trädet.** CoW skriver aldrig över ett block. Ändras ett block får det en ny plats,
  så föräldern får en ny pekare och måste också skrivas om, hela vägen upp till roten. En ensam
  ändring på 4 KiB i ett träd med fyra nivåer kan, om den bekräftas ensam, ge ett datablock plus fyra
  metadatablock i två kopior: ungefär nio gånger så mycket skrivet som användaren skrev. Det är den
  största risken för skrivförstärkning i en CoW-design.
- **Motmedel:**
  1. Transaktionsgrupper samlar många ändringar under några sekunder. Delade vägar i trädet skrivs
     en gång per transaktion, inte en gång per ändring.
  2. Avsiktsloggen (nedan) gör att `fsync` inte tvingar fram en hel transaktion.
  3. Stora noder och sammanhängande utsträckningar (extents), justerade till blockstorleken.
  4. **TRIM/discard** för block som inte längre används. Fördröjs tills inget giltigt överblock i
     ringen pekar på dem, eftersom äldre transaktioner behövs för återställning efter avbrott.
  5. Dubbla kopior av metadata (Redundans) fördubblar metadataskrivningarna. Det är en medveten
     kostnad för att inte förlora hela träd på en trasig sektor.
- **Mäts, lovas inte.** Testdisken räknar byte till enheten per byte användardata
  (skrivförstärkning), och testerna har en budget för den, på samma sätt som kärnans storlek.
  Uppmätt i B-trädet (december 2026), slumpade ändringar av 72 byte (nyckel + värde) i ett träd med
  5 000 poster: **1 ändring per transaktion ≈ 455x, 10 ≈ 218x, 100 ≈ 108x, 1 000 ≈ 25x** (med
  17 byte stora nycklar sedan steg 7a; med 8 byte var det 210x, 102x och 22x). Det är
  värsta fallet: pyttesmå poster utspridda över hela trädet, varje ändrad nod 4 KiB i två kopior,
  plus 8 KiB överblock per transaktion. Siffrorna visar varför transaktionsgrupper och
  avsiktsloggen är avgörande, och att små slumpade skrivningar (databaser) ska gå till en fil där
  CoW kan stängas av. Fildata i stora block får mycket lägre förstärkning: värden om 128 KiB i
  egna datablock gav 1,18x med ett värde per transaktion och 1,005x med 64 (steg 7a).
- **Jämförelse:** ext4 skriver metadata två gånger (journal och plats). F2FS är byggt för flash och
  skriver minst vid små slumpade skrivningar, och DFS kommer inte att slå det där. För databaser och
  VM-avbilder kan CoW stängas av per fil (nedan).
- **Storleksordning:** en Samsung 990 Pro 1 TB är klassad för 600 TB skrivet (TBW) [8], ungefär
  20 GB om dagen i 80 år. Slitaget är verkligt och ska hållas nere, men det är inte så att ett
  CoW-filsystem slår ut en modern SSD i förtid vid vanlig användning. SD-kort tål betydligt mindre.
- **Hårddiskar:** där är fragmentering problemet, inte slitage. CoW sprider ändrade block, och varje
  hopp kostar en sökning (millisekunder). Allokatorn ska därför skriva varje transaktion
  sekventiellt, hålla en fils block nära varandra och flytta ihop fragmenterade filer i bakgrunden.
  Defragmentering skriver om data, så den görs bara på roterande enheter, aldrig på flash.
  Enhetstypen (roterande eller flash) väljer allokeringspolicy och kan sättas för hand.

## Hastighet

- CoW fragmenterar vid slumpvisa skrivningar (databaser, VM-avbilder): CoW kan stängas av per fil eller
  volym (då gäller inte ögonblicksbilder för den filen fullt ut, och det ska synas).
- **Avsiktslogg** (som ZFS ZIL) för snabb `fsync`. Loggen krypteras med samma nonce-regel.
- **Komprimering** (LZ4 standard, zstd valbart) gör ofta skrivningar snabbare.
- **Asynkron I/O** via delade köer (se [IPC.md](IPC.md)), byggt för NVMe:s många köer.
- **Cache** (ARC-liknande), delad med program via minnes-capabilities.

## Indexering

1. **Filsystemets uppslag** (sökväg → fil) går via B-träd och behöver inget extra index.
2. **Sökindex** (innehåll, taggar) är en tjänst i användarläge:
   - Filsystemet för en **ändringsjournal** så att indexeraren aldrig behöver skanna om.
   - **Indexet för en krypterad volym lagras i samma volym**, annars läcker indexet.
   - **Filtolkarna kör i sandlåda** med capability bara till filen de tolkar.
   - Indexet ser bara det användaren gett det capability till.

## Annat

- **Strömavbrott:** filsystemet är efter omstart i den senast bekräftade transaktionen, *förutsatt* att
  disken respekterar flush/FUA och skrivordningen. Testas med simulerade avbrott (se
  [TESTING.md](TESTING.md)).
- **Skrubbning:** läs och verifiera allt periodiskt, laga från en redundant kopia om det finns.
- **TRIM** på krypterad disk visar vilka block som är lediga. Accepterat läckage, dokumenterat.
- **SD-kort på Pi 5** är långsamt och slits. Rekommendera NVMe.

## Byggordning för DFS-biblioteket

1. Format v0 med alla fält ovan, `alg = none`, CoW, transaktioner, checksummor. Simulering av
   strömavbrott från första dagen.
2. Volymer, kvoter, ögonblicksbilder.
3. Kryptering (nonce-regeln, nyckelhierarki), `dfs-recovery`.
4. Komprimering, avsiktslogg, ändringsjournal.
5. Send/receive, krympning av pool, omkryptering i bakgrunden.

## Öppna frågor

- ~~Ska blockpekaren bära hela saltet eller en referens till en salttabell per txg?~~ Besvarad i
  format v0: hela saltet ligger i pekaren (se [DFS_FORMAT.md](DFS_FORMAT.md)).
- Spegling/RAID: när spegling och paritet kommer, bara spegling först? (Förslag: ja. RAID5/6 är där
  btrfs har haft mest problem.)
- Fryses formatet till v1 när DFS integreras (v0.8) eller senare?

## Källor

1. btrfs status, https://btrfs.readthedocs.io/en/latest/Status.html
2. The Register om bcachefs som DKMS (sep 2025), https://www.theregister.com/2025/09/25/bcachefs_dkms_modules/ , https://linuxiac.com/linux-kernel-6-18-to-ship-without-bcachefs/
3. Wikipedia, ReFS, https://en.wikipedia.org/wiki/ReFS
4. Microsoft, "Announcing ReFS Boot for Windows Server Insiders" (feb 2026), https://techcommunity.microsoft.com/blog/WindowsServerNewsandBestPractices/announcing-refs-boot-for-windows-server-insiders/4496592
5. RedoxFS, https://docs.rs/crate/redoxfs/latest
6. RFC 8452, AES-GCM-SIV, https://www.rfc-editor.org/rfc/rfc8452
7. OpenZFS, `zfsprops(7)`, `copies` och `redundant_metadata`, https://man.freebsd.org/zfsprops
8. Samsung, 990 PRO datablad (TBW per kapacitet), https://download.semiconductor.samsung.com/resources/data-sheet/Samsung_NVMe_SSD_990_PRO_Datasheet_Rev.1.0_10129514072296.pdf

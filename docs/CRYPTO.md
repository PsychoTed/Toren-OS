# Kryptografi

Status: beslut och design, inget implementerat. Diskformatet som använder detta står i [DFS.md](DFS.md),
bootkedjan i [BOOT.md](BOOT.md). Beslutet om algoritmer har en egen ADR:
[ADR-0009](adr/0009-kvantsaker-kryptografi.md).

## Läget december 2026 (faktakoll)

- **NSA, 2 december 2026:** råder ägare av nationella säkerhetssystem att gå över till kvantsäker
  kryptografi *omedelbart*. Skälen är "harvest now, decrypt later" och att ledande AI-företag har
  informerat USA:s regering om upptäckter som påverkar säkerheten i "vissa kryptografiska system som
  används i dag", ett hot NSA skiljer från det kända kvanthotet. NSA prioriterar kvantsäkra
  firmware-signaturer, hårdvarurötter och krypto-agilitet. [1]
- **Vad vi inte vet:** NSA säger inte vilka system det gäller. Det offentliga materialet är Anthropics
  artiklar från 30 november 2026: en kvantalgoritm mot strukturerade gitter (matematiken bakom ML-KEM
  och ML-DSA) som är "galaktisk", alltså långt dyrare än kända attacker. Ingen nyckel i bruk blir
  svagare, men 21 kryptografer (CIRG) räknar med att attacken förbättras. [2][3]
- **RSA och ECC:** sårbara för en tillräckligt stor kvantdator sedan 1994 (Shor). Uppskattningen för
  RSA-2048 är nu under en miljon brusiga qubits i ungefär en vecka (Google, maj 2025). Dagens maskiner
  har ungefär 100 till 1 000. [4]
- **NIST IR 8547** (slutlig 27 oktober 2026): RSA, ECDSA, EdDSA, ECDH m.fl. deprecated efter 2030,
  förbjudna efter 2035. [5]
- En preprint (Luo, 2026) som påstod sig knäcka ML-KEM har allvarliga fel enligt granskare. [6]
- **Implementationsfel är den mest konkreta risken:** KyberSlash (2024) krävde patchar i de flesta
  ML-KEM-bibliotek. [7]
- Den externa granskningen (dec 2026) verifierade inte källorna ovan. De är kontrollerade här mot
  länkarna i källistan, men 2026-uppgifterna är färska och kan komma att nyanseras.

**Slutsats:** svaret på okända svagheter är inte att gissa rätt algoritm, utan att **blanda familjer**
(hash + gitter + klassiskt där det är billigt) och att **kunna byta snabbt**.

## CNSA 2.0: referens, inte dogm

CNSA 2.0 är NSA:s krav för nationella säkerhetssystem. Det är den strängaste offentliga profilen och
en bra referens, men Disruption OS är ett generellt system för en enskild ägare, med en annan hotbild
och en helt annan driftsorganisation. Vi följer CNSA 2.0 där det inte kostar något, och avviker
öppet där det finns skäl. [8][9]

| Syfte | CNSA 2.0 | Vårt val | Avvikelse? |
|---|---|---|---|
| Symmetrisk kryptering | AES-256 | AES-256-GCM-SIV eller AES-256-GCM (se DFS.md), XChaCha20-Poly1305 utan AES-hårdvara | Nej (ChaCha bara som reserv) |
| Hash | SHA-384/512 | SHA-384/512 för allt säkerhetskritiskt. BLAKE3 bara för icke-säkerhetskritiska checksummor | Nej |
| Nyckelutväxling | ML-KEM-1024 | ML-KEM-1024 + X25519 i egna protokoll. TLS: X25519MLKEM768 som golv, SecP384r1MLKEM1024 där det går (RFC 10024) [10] | Hybrid, se nedan |
| Signaturer | ML-DSA-87. LMS/XMSS för firmware och mjukvara | **SLH-DSA-SHA2-256s + ML-DSA-87** (båda måste stämma) | Ja: SLH-DSA är inte godkänd i CNSA 2.0, se nästa avsnitt |
| Hybrid | Krävs inte, ses som mellansteg [9] | Hybrid överallt | Ja: medvetet |

## LMS eller SLH-DSA för rot och boot

Rev. 2 av arkitekturen valde LMS för boot-kedjan, eftersom CNSA 2.0 godkänner LMS och inte SLH-DSA.
Granskningen ifrågasatte det, med rätta.

| | LMS (SP 800-208) | SLH-DSA (FIPS 205) |
|---|---|---|
| Säkerhet vilar på | Bara hashfunktionen | Bara hashfunktionen |
| Tillstånd | **Tillståndsbaserat.** Varje engångsnyckel får användas exakt en gång. Återanvändning = nyckeln kan förfalskas | **Tillståndslöst** |
| Signaturstorlek | Liten (några KB eller mindre) | Stor: 7 856 byte (128s), 16 224 (192s), 29 792 (256s) |
| Signering | Snabb | Långsam för s-varianterna (bråkdelar av en sekund till sekunder). Spelar ingen roll för sällsynta signaturer |
| Verifiering | Snabb | Snabb nog för boot (millisekunder) |
| CNSA 2.0 | Godkänd | Inte godkänd |
| Driftsrisk | Signeringsmaskinen går sönder, en backup återställs, två utvecklare signerar från samma nyckel, en krasch mitt i signering: alla kan leda till återanvänd engångsnyckel | Inga tillståndsrisker |

**Beslut:** SLH-DSA. Den matematiskt mest effektiva lösningen är inte den säkraste i praktisk drift, och
ett hobbyprojekt utan HSM och rutiner för tillståndshantering ska inte bära LMS driftsrisk. Storleken
spelar ingen roll för en kärnbild eller ett uppdateringsmanifest. LMS behåller ett `alg_id` i formatet
och kan användas senare om projektet får en HSM med säker räknare.

**Kombination:** SLH-DSA-SHA2-256s + ML-DSA-87, båda måste stämma. SLH-DSA skyddar om gitter faller,
ML-DSA-87 skyddar mot en bugg i SLH-DSA-implementationen och är CNSA-godkänd. Samma kombination
används för rotnyckel, boot-komponenter och uppdateringar, så det finns ett enda signaturformat att
granska. Signaturstorlek totalt cirka 34 KB per signerat objekt.

## Nyckelhierarki (gemensam för DESIGN, DFS och BOOT)

```
 Lösenord ──Argon2id──► KEK_lösen ──┐
                                    ├─(packar in, var för sig)─► Huvudnyckel (slumpad, 256 bit)
 Återställningsnyckel (24 ord) ─────┤                              │
   ──HKDF-SHA-384──► KEK_återst     │                              ├─► Volymnyckel A (gen 1, 2, ...)
                                    │                              ├─► Volymnyckel B
 (valfritt) TPM + PIN ─► KEK_tpm ───┘                              └─► Volymnyckel C
```

- **Huvudnyckeln genereras slumpmässigt** och härleds aldrig från lösenord eller återställningsnyckel.
  Lösenordet och återställningsnyckeln skyddar varsin krypterad kopia av den.
- Byta lösenord = packa om huvudnyckeln, ingen omkryptering av disken.
- Återställningsnyckeln räcker ensam, utan det gamla lösenordet.
- 24 ord BIP-39-stil = 256 bitar entropi + kontrollsumma. Eftersom entropin redan är full behövs ingen
  Argon2id för den, HKDF räcker.
- Volymnycklar är slumpade och har **generationer** (`key_gen`) för nyckelbyte.
- Varje användare har en egen huvudnyckel. Systemets egen konfiguration ligger under System Owner
  (se [IDENTITY.md](IDENTITY.md)).
- Nyckelpaketen och deras format är öppet dokumenterade, så att `dfs-recovery` kan läsa dem (princip 1).
- Vid installation måste användaren spara återställningsnyckeln och bekräfta den innan något krypteras.

### Nyckelplatser och flyttbarhet

Varje inpackad kopia av huvudnyckeln ligger i en **nyckelplats** (key slot). Platserna är oberoende av
varandra, och vilken som helst av dem räcker.

- **Återställningsnyckeln (256 bitar, 24 ord) är hårdvaruoberoende och finns alltid.** Den fungerar på
  vilken dator som helst och i `dfs-recovery`, utan TPM, utan Secure Boot och utan Disruption OS.
- **TPM + PIN är en bekvämlighet, aldrig den enda vägen in.** Ingenting som behövs för att låsa upp eller
  verifiera disken får vara bundet till den första datorns TPM, så att disken kan flyttas.
- En bärbar nyckel (nyckelfil på USB eller FIDO2 `hmac-secret`) kan bli ytterligare en plats senare.
- Varje nyckelplats är AEAD-krypterad med platsens metadata (typ, `alg_id`, Argon2id-parametrar,
  volym-UUID) som associerad data. Den som ändrar parametrarna på disken får en misslyckad upplåsning,
  inte en svagare.
- Lösenords- och återställningsplatsen är redan kvantsäkra (Argon2id, HKDF, AES-256). Asymmetrisk
  krypto (ML-KEM) behövs bara där någon ska kunna kryptera utan att ha hemligheten.

### Låsning: framtida designkoncept

**Inte beslutat, inte byggt och ingen säkerhetsgaranti.** Idén (John, 2026-12-09): användaren ska
inte bara styra *vem* som får läsa data (capabilities), utan också *när* datan alls är kryptografiskt
tillgänglig. Tre koncept att utreda inför DFS-integrationen:

| Koncept | Vad som händer | Förebild |
|---|---|---|
| **Standard Lock** | Skärmen låses. Nycklarna för användarens vanliga domäner finns kvar i RAM, så bakgrundsarbete kan fortsätta | Vanligt skärmlås, Apple klass C [13] |
| **Vault Lock** | Nycklarna för utvalda krypteringsdomäner (t.ex. en volym med dokument) nollställs vid låsning. Upplåsning kräver en nyckelplats igen | Apple klass A, som kastar klassnyckeln strax efter låsning [13] |
| **Secure Logout** | Alla användarens nycklar nollställs, användarens processer avslutas och filsystemets cache töms. Samma läge som före inloggning | Android före första upplåsning (BFU) [14], GrapheneOS automatiska omstart [15] |

Krav om konceptet byggs:

- **Oberoende krypteringsdomäner ska kunna låsas utan att någon kvarvarande nyckel kan öppna dem igen.**
  Ligger huvudnyckeln (eller någon annan nyckel som packar in domänens nyckel) kvar i RAM, är låsningen
  meningslös: den som läser RAM packar bara upp domännyckeln igen. Huvudnyckeln får därför inte finnas
  kvar i RAM efter inloggning, eller så måste låsbara domäner packas in av en nyckel som själv nollställs.
- Låsning ska vara en sekvens i användarläge (sessionstjänst, nyckeltjänst, DFS), inte logik i kärnan.
  Kärnan bidrar med frysning av processer och återkallelse av capabilities (mikrokärna, ADR-0003).
- Nollställning måste överleva kompilatorn (`zeroize`) och omfatta kopior, t.ex. expanderade
  AES-rundnycklar. Det ska testas, inte antas.

Begränsningar, som ska stå i gränssnittet:

- **Processfrysning och nyckelradering tar inte bort data som redan är dekrypterad.** Det ett program
  har läst finns kvar i programmets minne, i delat minne och i grafikkortets VRAM (texturer, bildbuffertar)
  tills programmet avslutas och minnet skrivs över. Samma gräns som för återkallelse av capabilities
  (CAPABILITIES.md).
- Skydd mot DMA-angrepp förutsätter IOMMU (MEMORY.md). Skydd mot kylda minnen förutsätter
  minneskryptering (SME/TME), som inte finns än.
- Medan skärmen är upplåst skyddar inget av detta mot kod som kör som användaren.
- Program och nätverkssessioner kan bete sig oväntat när de fryses.

Inga bakdörrar och ingen försvagning av låsning för att den kan missbrukas (princip 1 i DESIGN.md).

## Krav från dag ett

1. Det första Disruption OS någonsin signerar använder signaturformatet ovan. Det finns aldrig en
   version som litar på enbart RSA/ECC.
2. **Skriv aldrig egna primitiver.** Granskade bibliotek (RustCrypto, aws-lc-rs), tidskonstant kod,
   testvektorer från NIST.
3. Diskkryptering är symmetrisk och behöver ingen kvantkrypto (Grover halverar i bästa fall
   säkerhetsnivån, 256 bitar räcker).

## Krypto-agilitet (krav)

- **Algoritm-ID + version** först i varje krypterat block, nyckelpaket, signatur och manifest.
- **Utrymme för stora PQ-objekt:** ML-DSA-87 publik nyckel 2 592 byte, signatur 4 627 byte. ML-KEM-1024
  chiffertext 1 568 byte. SLH-DSA-256s signatur 29 792 byte. Fält för signaturer dimensioneras för
  minst 64 KiB.
- **Flera signaturer per objekt** (lista), så att ett byte kan göras med överlapp.
- **Nyckelbyte och omkryptering i bakgrunden** (DFS `key_gen`).
- **Återkallelse:** en uppdatering av kryptopolicyn (se nedan) kan förbjuda en algoritm eller nyckel.
  Systemet vägrar sedan lita på något som bara är signerat med den.
- **Inventering: `crypto status`** (och `--json`) listar varje algoritm och nyckel som används för disk,
  boot, uppdateringar och nätverk.

## Signerad kryptopolicy (öppen punkt, krav till v0.9)

Ett algoritm-ID räcker inte. Om verifieraren accepterar "vilken listad algoritm som helst" kan en
angripare välja den svagaste, och flexibiliteten blir ett nedgraderingsangrepp. Därför ska systemet ha
en **kryptopolicy**: ett litet dokument, signerat med rotnyckeln, som säger:

- vilka **kombinationer** som är obligatoriska per användning (t.ex. boot: SLH-DSA-SHA2-256s *och*
  ML-DSA-87), inte bara vilka algoritmer som finns,
- vilka algoritmer som är **utfasade** (gammal data får fortfarande läsas och verifieras, men inget nytt
  signeras eller krypteras med dem),
- vilka som är **förbjudna** (ingenting som bara vilar på dem godtas),
- ett **policyversionsnummer** som bara får öka (samma anti-rollback-mekanism som M i BOOT.md).

Regler som ska gälla:

1. Verifieraren kräver den kombination policyn anger för användningen. Objektets eget `alg_id` kan
   aldrig välja en svagare väg.
2. **Övergång mellan policyer:** en ny policy måste vara signerad enligt den *gamla* policyns krav (och
   den nyas), så att en angripare inte kan införa en egen policy.
3. En policy med lägre version än den senast godtagna avvisas.
4. Policyns hash ingår i det som mäts vid boot, och `crypto status` visar aktiv policy och version.

Exakt format och var policyn lagras bestäms inför v0.9.

## Hårdvarurötter, utanför vår kontroll

Pi 5:s inbyggda secure boot använder RSA-2048 i OTP [11], och x86-datorers UEFI Secure Boot bygger på
RSA-2048-nycklar från tillverkare och Microsoft. Vår kedja tar över så tidigt som möjligt och verifierar
allt därefter med vårt eget format. Firmwarens RSA-steg är den svaga länken, och det står i
`security` och i [BOOT.md](BOOT.md).

## Öppna frågor

- Räcker SLH-DSA-SHA2-192s för boot-komponenter (hälften så stora signaturer), med 256s bara för rotnyckeln?
- Ska nätverksidentiteter (TLS-klientcertifikat, SSH) följa samma kombination eller standardernas?
- HQC (utvald av NIST mars 2025, FIPS på gång [12]) som andra nyckelutväxlingsfamilj när standarden finns.
- Låsning (ovan): ska Vault Lock gälla volymer eller kataloger? Går snabb upplåsning (biometri, kort PIN)
  utan TPM utan att försvaga kravet på oberoende domäner? Troligen inte.

## Källor

1. NSA, "NSA Advises Immediate Transition to Post-Quantum Cryptography to Protect Nation" (2 dec 2026), https://www.nsa.gov/Press-Room/Press-Releases-Statements/Press-Release-View/Article/4662430/nsa-advises-immediate-transition-to-post-quantum-cryptography-to-protect-nation/
2. PostQuantum.com om Anthropics gitterartiklar (1 dec 2026), https://postquantum.com/post-quantum/anthropic-lattice-attack-ml-kem/
3. The Hacker News (dec 2026), https://thehackernews.com/2026/12/anthropics-ai-discovers-new-attack-on.html
4. Google Security Blog (maj 2025), https://blog.google/security/tracking-cost-of-quantum-factori/ , Gidney, https://arxiv.org/abs/2505.15917
5. CSA om NIST IR 8547 (okt 2026), https://labs.cloudsecurityalliance.org/research/csa-research-note-nist-ir8547-pqc-transition-20261030-csa-st/
6. PostQuantum.com om Luos preprint (maj 2026), https://postquantum.com/security-pqc/luo-ml-kem-quantum-attack-analysis/
7. KyberSlash, TCHES 2025, https://tches.iacr.org/index.php/TCHES/article/view/12046 , Bernstein om hybrider, https://blog.cr.yp.to/20260630-risk.html
8. NSA, CNSA 2.0 FAQ, https://media.defense.gov/2022/Sep/07/2003071836/-1/-1/0/CSI_CNSA_2.0_FAQ_.PDF
9. Entrust om CNSA 2.0 och NSA:s syn på hybrid (maj 2024), https://www.entrust.com/blog/2024/05/nsa-announces-update-to-commercial-national-security-algorithm-suite-2-0-and-quantum-computing-faq
10. RFC 10024 (aug 2026), https://datatracker.ietf.org/doc/rfc10024/
11. Raspberry Pi, Security architecture, https://www.raspberrypi.com/documentation/security/security-architecture.html
12. NIST, HQC, https://csrc.nist.gov/News/2025/hqc-announced-as-a-4th-round-selection
13. Apple Platform Security, Data Protection classes, https://support.apple.com/guide/security/secb010e978a/web
14. Android, File-based encryption, https://source.android.com/docs/security/features/encryption/file-based
15. GrapheneOS automatisk omstart (sekundärkälla), https://dev.to/onsen/grapheneos-protecting-your-locked-device-from-data-extraction-1bj1

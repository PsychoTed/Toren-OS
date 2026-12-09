# Ändringslogg

Formatet följer [Keep a Changelog](https://keepachangelog.com/sv/1.1.0/). Versioner följer
färdplanen i [docs/ROADMAP.md](docs/ROADMAP.md). ABI-ändringar markeras särskilt (se docs/ABI.md).

## [Ej släppt]

### Dokumentation (låsklasser, redundans och flyttbarhet, 2026-12-09)
- ADR-0017 (grundprincip, princip 8 i DESIGN.md): inga bakdörrar, ingen nyckeldeposition och ingen
  försvagning av skydd för att de kan missbrukas.
- ADR-0018: låsklasser per volym (L0 System, L1 Efter inloggning, L2 Bara upplåst, L3 Skriv när låst,
  L4 Valv). Användaren styr när data är kryptografiskt tillgänglig. Huvudnyckeln finns aldrig kvar i
  RAM. Låsningssekvens, kallt läge och ärliga gränser (frusna program behåller det de läst).
  Nya invarianter D5 och D6 i SECURITY_MODEL.md.
- CRYPTO.md: nyckelplatser och flyttbarhet (TPM aldrig enda vägen in, AEAD-skyddade platser,
  ML-KEM bara där någon ska kryptera utan hemligheten).
- DFS.md: redundans per volym (`kopior`, spegling, senare paritet; metadata alltid två kopior),
  överblock på 64 KiB utan asymmetrisk signatur (MAC räcker, signaturer hör till systemvolym och
  uppdateringar). Underlag: externt förslag (Gemini) som John delade, granskat och delvis avvisat.
- ROADMAP 0.8: låsklasser och redundans.

## [0.2.1] – 2026-12-08

### Säkerhet (rättelse av 0.2)
- **Fysisk W^X.** I 0.2 var kärnkoden skrivbar via sitt HHDM-alias: alla 14 kodsidor kunde skrivas via
  den direkta mappningen av fysiskt minne, trots att kodens egen mappning var skrivskyddad. Hittat efter
  extern granskning. Kärnans avbild speglas nu bara läsbart. Se ADR-0015 (ersätter ADR-0007).
- `audit()` granskar nu även per fysisk sida (alla alias), och JIT-dubbelmappning räknas separat som
  kontrollerat undantag. `security` visar båda nivåerna.
- Nya tester i `selftest`: kärnkoden är skrivskyddad via HHDM, och granskningen upptäcker ett JIT-alias
  som försvinner när blocket frigörs (10 tester totalt). Nytt läge `crash hhdm`.
- JIT-testet frigör sitt minne (`mm::jit::free`).

### Dokumentation (konsol och resurser)
- ADR-0016: konsolens färgschema är fastställt som standard och ändras bara genom en ny ADR.
  Kommentar i `console.rs` pekar dit.
- ROADMAP 0.3: testerna mäter kärnans storlek och RAM i vila och jämför med förra versionen.

### Dokumentation (GUI)
- Nytt dokument `docs/GUI.md`: designriktning för skrivbordsmiljön (koncept, inte beslut). Länkat från
  ARCHITECTURE.md, README och ROADMAP (0.12). Avsnitt 8 kompletterat med säkerhetskrav för inmatning,
  urklipp och skärminnehåll.

### Dokumentation (2026-12-08, efter andra externa granskningen)
- ADR:er är historiska dokument: ändringar görs med nya ADR:er (fältet Ersätter / status Ersatt av).
  ADR-0001–0014 är utgångsläget. Nytt fält **Typ** (grundprincip, arkitektur, säkerhetspolicy,
  teknikval, implementation, algoritmval) i alla ADR:er (även ADR-0015) och i mallen.
- BOOT.md: installerad version, bekräftad version och lägsta säkerhetsversion är skilda begrepp, med
  exakta regler för när var och en flyttas fram, så att automatisk återgång och anti-rollback inte krockar.
- CAPABILITIES.md: capability-budget per process, gräns för trädets djup och avbrytbar återkallelse är
  krav före v0.5.
- CRYPTO.md: signerad kryptopolicy (obligatoriska kombinationer, utfasade och förbjudna algoritmer,
  verifierade övergångar, skydd mot nedgradering) som krav till v0.9.
- ADR-0008: MIT och Apache-2.0 kräver att licenstexter och upphovsrättsnotiser följer med vid distribution.
- README och ROADMAP: dokumentationen räcker för nu, fokus tillbaka på koden.

### Dokumentation (2026-12-08, efter extern granskning)
- Principer 5–7 tillagda i DESIGN.md: användaren har kontrollen, transparens som standard, fel isoleras.
- En enda färdplan, `docs/ROADMAP.md`. Ny ordning: tester och användarläge först, DFS utvecklas som
  separat bibliotek och integreras i 0.8, verifierad boot 0.9.
- Nya dokument: SECURITY_MODEL, THREAT_MODEL, CAPABILITIES, IPC, ABI, DFS, CRYPTO, BOOT, IDENTITY,
  COMPATIBILITY, TESTING, `adr/` (ADR-0001–0014), samt SECURITY, CONTRIBUTING och
  THIRD_PARTY_NOTICES i roten.
- ARCHITECTURE.md är nu en översikt med dokumentkarta. Detaljer har flyttat till egna dokument.
- Säkerhetslöften nyanserade: varje garanti anger sina förutsättningar (SECURITY_MODEL.md).
- Kryptografi: SLH-DSA + ML-DSA-87 för signaturer i stället för LMS (tillståndsbaserad signering är en
  driftsrisk). CNSA 2.0 är referens, inte dogm.
- DFS: formell nonce-regel som håller vid återställda ögonblicksbilder, kloner och återställda
  diskavbilder. AES-256-GCM-SIV utvärderas som förstahandsval. Diskformatet har alla kryptofält från
  första skrivbara versionen. `dfs-recovery` och öppet format är krav.
- En gemensam nyckelhierarki (slumpad huvudnyckel, inpackad av lösenord och återställningsnyckel).
- Filnamnspolicy per volym, med lagrad Unicode-version.
- Kärnan ska skicka strukturerade händelser, översättning (Fluent) sker i användarläge. `--json` tidigt.
- Rhai kör aldrig i ring 0 och får resursgränser.
- Ägarskap: User, Administrator, System Owner. Identitetsmodell.
- CONTRIBUTING: regeln att kod och dokumentation ändras i samma commit.
- Källkoden flyttad till ett git-repo med historik från v0.1 (taggarna v0.1, v0.1.1, v0.2).

## [0.2] – 2026-12-08
### Tillagt
- Buddy-allokator, egna sidtabeller, heap i kärnan.
- W^X i hela kärnan med granskning av alla sidtabeller, KASLR, skyddssidor, nollställning,
  SMEP/SMAP/UMIP där CPU:n har dem.
- JIT-minne via dubbelmappning.
- APIC-timer (100 Hz), tangentbord och seriell port via avbrott. Processorn sover när inget händer.
- Kommandon: `security`, `selftest`, `pools`, `acpi`, `uptime`, `sleep`, `crash wx|nx|null|stack`.
- Licensfiler: MIT OR Apache-2.0.

## [0.1.1] – 2026-12-08
### Tillagt
- Flerspråkigt gränssnitt (engelska, svenska) via meddelande-ID:n.
- Språk och tangentbordslayout som separata inställningar på bootraden.

## [0.1] – 2026-12-08
### Tillagt
- Boot via Limine (BIOS och UEFI) i QEMU x86_64, grafisk textkonsol, PS/2-tangentbord (se, us),
  seriell konsol, skal med DOS- och Linux-namn, felskärm för CPU-undantag.
- aarch64-stomme som kompilerar.

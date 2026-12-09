# DFS diskformat v0

Status: **utkast, inte fryst** (formatversion 0.4). Beskriver exakt det som `dfs/src/format/`
kodar och avkodar i dag. Kod och detta dokument ändras i samma commit, och testerna i
`dfs/tests/format.rs` låser varje fältposition mot tabellerna nedan. Designen och motiveringarna
står i [DFS.md](DFS.md), kryptografin i [CRYPTO.md](CRYPTO.md).

Varför ett eget dokument: invariant D3 i [SECURITY_MODEL.md](SECURITY_MODEL.md) kräver ett öppet
format som `dfs-recovery` och andra kan läsa utan Disruption OS. DFS.md förklarar *varför*, det här
dokumentet säger *exakt hur* bytes ligger, och blir den frysta specifikationen för v1.

**Vad som finns i v0.4:** etikett, överblock, blockpekare, ordningen för att skapa, montera
och bekräfta, trädnoder med värden i lövet eller i datablock, filer, kataloger, och regler för
ledigt utrymme, med fält för kryptering, komprimering och nyckelgenerationer från början. **Inte
än:** nyckelplatsernas innehåll, kryptering. Det som inte finns står uttryckligen som reserverat.

## Allmänt

- Allt är **little-endian**. Positioner och storlekar i byte om inget annat sägs.
- Blockstorlek **4096 byte** (lagras i etiketten som log2 = 12). Blocknummer räknas från enhetens
  början.
- **Reserverade fält måste vara noll** när de skrivs och kontrolleras när de läses. Ett reserverat
  fält som inte är noll avvisas (`ReservedNotZero`), så att en senare version kan ge fältet en
  betydelse utan att äldre kod missförstår det.
- **Kanonisk kodning:** varje struktur som godtas kodas om till exakt samma byte (testat med
  slumpade indata). Det finns alltså aldrig två olika byte-följder för samma värde.
- **Versionsregel under utveckling:** huvudversion 0 lovar ingen kompatibilitet. Varje ändring av
  formatet ökar underversionen, och koden läser bara exakt sin egen version. Från v1 gäller
  funktionsflaggorna nedan i stället.
- **Checksummor** är SHA-384 (RustCrypto `sha2`). De skyddar mot korruption, inte mot angripare:
  den som kan skriva på disken kan räkna om dem. Autentisering (MAC, AEAD) kommer med krypteringen.

## Enhetens layout

| Område | Block | Storlek |
|---|---|---|
| Etikett A | 0 | 1 block |
| Nyckelplatser A | 1 till 16 | 16 block (64 KiB) |
| Överblocksring A | 17 till 48 | 32 platser à 1 block |
| Dataområde | 49 till N − 50 | resten |
| Överblocksring B | N − 49 till N − 18 | 32 platser |
| Nyckelplatser B | N − 17 till N − 2 | 16 block |
| Etikett B | N − 1 | 1 block |

N = enhetens storlek i block. Minsta enhet: 2 × 49 + 64 = **162 block** (648 KiB). Layouten är en
deterministisk funktion av N. Etiketten lagrar ändå alla positioner, och läsaren kräver att de
stämmer med den beräknade layouten (`GeometryMismatch`), så att en ändrad layout aldrig tolkas fel.

Kopiorna ligger i var sin ände av enheten, så att ett trasigt område i början (t.ex. en överskriven
partitionstabell) eller slutet inte förstör båda.

**Nyckelplatser:** reserverat område, skrivs som nollor i v0. Formatet definieras när krypteringen
byggs och skyddas då av en incompat-funktionsflagga.

## Etikett

Enhetens statiska beskrivning. Skrivs när poolen skapas och ändras inte vid vanliga transaktioner.
Ett block, båda kopiorna identiska utom fältet `copy`.

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 8 | `magic` | `"DFS-LABL"` |
| 8 | 2 | `format_major` | 0 |
| 10 | 2 | `format_minor` | 1 |
| 12 | 1 | `block_size_log2` | 12 |
| 13 | 1 | `copy` | 0 = A (block 0), 1 = B (block N − 1). Måste stämma med var etiketten lästes |
| 14 | 2 | reserverat | 0 |
| 16 | 16 | `pool_uuid` | Poolens UUID |
| 32 | 16 | `device_uuid` | Enhetens UUID |
| 48 | 8 | `device_blocks` | N, minst 162 |
| 56 | 8 | `keyslots_a` | 1 |
| 64 | 8 | `ring_a` | 17 |
| 72 | 8 | `data_start` | 49 |
| 80 | 8 | `data_blocks` | N − 98 |
| 88 | 8 | `ring_b` | N − 49 |
| 96 | 8 | `keyslots_b` | N − 17 |
| 104 | 4 | `keyslot_blocks` | 16 |
| 108 | 4 | `ring_slots` | 32 |
| 112 | 3936 | reserverat | 0 |
| 4048 | 48 | `checksum` | SHA-384 över byte 0 till 4047 |

Läsordning: magiskt värde, checksumma, version, övriga fält. Inget fält används innan checksumman
stämt. UUID:er genereras inte av biblioteket utan tillhandahålls av den som skapar poolen, från en
kryptografisk slumpkälla.

## Överblock

Roten för en bekräftad transaktion (txg). Överblocket för `txg` skrivs till plats `txg mod 32` i
**båda** ringarna. Vid montering läses alla 64 platserna, och det giltiga överblocket med högst txg
vinner. Platsen ska vara skriven efter att data och metadata för transaktionen är flushade (DFS.md,
skrivordning), så varje överblock som finns på disken pekar på ett fullständigt träd.

En plats med bara nollor är **tom** (aldrig skriven). Allt annat måste vara ett giltigt överblock,
annars räknas platsen som skadad.

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 8 | `magic` | `"DFS-UBER"` |
| 8 | 2 | `format_major` | 0 |
| 10 | 2 | `format_minor` | 1 |
| 12 | 4 | reserverat | 0 |
| 16 | 16 | `pool_uuid` | Samma som i etiketten (kontrolleras vid montering) |
| 32 | 8 | `txg` | ≥ 1, och `txg mod 32` = platsens index (`WrongSlot`) |
| 40 | 8 | `features_compat` | Se funktionsflaggor |
| 48 | 8 | `features_ro_compat` | Se funktionsflaggor |
| 56 | 8 | `features_incompat` | Se funktionsflaggor |
| 64 | 128 | `root` | Blockpekare till poolens rotträd, eller 128 nollor (inget träd än). Rotens `birth_txg` ≤ `txg` |
| 192 | 1 | `mac_alg` | 0 = ingen. 1 reserverat för HMAC-SHA-384 |
| 193 | 3 | reserverat | 0 |
| 196 | 4 | `mac_key_gen` | 0 när `mac_alg` = 0 |
| 200 | 48 | `mac` | 0 när `mac_alg` = 0 |
| 248 | 3800 | reserverat | 0 |
| 4048 | 48 | `checksum` | SHA-384 över byte 0 till 4047 |

Ingen tidsstämpel: den skulle ligga okrypterad och visa när poolen användes. Behövs tid (t.ex. för
att välja en äldre transaktion vid återställning) läggs den i det krypterade trädet.

Kodaren kontrollerar samma regler som avkodaren innan den skriver, så koden skriver aldrig ett
överblock som den själv skulle avvisa.

## Skapa, montera och bekräfta

Ordningen är en del av formatet: en annan implementation som skriver DFS måste följa den för att
garantierna efter strömavbrott ska gälla. `flush` betyder att allt skrivet före är beständigt.

**Skapa en pool:**

1. Skriv nollor i båda etiketterna → flush. Nu finns ingen pool på enheten.
2. Skriv nollor i båda ringarna → flush. Gamla överblock är borta innan någon etikett finns.
3. Skriv etikett A och B, och bekräfta transaktion 1 (nedan) med tom rot.

Avbryts det ger montering den gamla poolen orörd (avbrott före steg 1:s flush), ingen pool, eller
den nya poolen, aldrig en äldre transaktion ur den gamla poolen. Utan steg 1 kunde en delvis
nollställd ring visa ett äldre överblock från den gamla poolen, vars block kan ha återanvänts
(hittat av testet `power_cut_during_create_over_old_pool`).

**Bekräfta transaktion `txg`:** alla block som roten pekar på är skrivna → flush → skriv
överblocket till plats `txg mod 32` i ring A och ring B → flush. Först därefter är transaktionen
bekräftad. Misslyckas någon skrivning får inget mer skrivas förrän poolen monterats om.

**Montera:** läs båda etiketterna. Används en giltig; är båda giltiga måste de vara lika. Storleken
i etiketten måste vara enhetens storlek. Läs alla 64 ringplatser, hoppa över tomma, skadade och
sådana med annan `pool_uuid`, och välj det giltiga överblocket med högst `txg`.

**Motstridiga överblock (DFS-005).** Finns två giltiga överblock med samma `txg` men olika innehåll
väljs ingetdera, oavsett i vilken ordning de lästes: checksumman visar bara att båda skrivits
avsiktligt, inte vilket som är rätt. Transaktionen hoppas över som om den vore skadad, och
monteringen tar den högsta entydiga. Numret räknas ändå som sett, så nästa transaktion får ett
högre och ersätter aldrig någotdera. Det är säkert, eftersom block återanvänds först när ringen
inte längre kan ge tillbaka en transaktion som använder dem (Ledigt utrymme). Det kan uppstå efter
ett skrivfel mellan ring A och B följt av en ny montering som inte såg numret, eller på en
manipulerad disk. Att undersöka båda träden skulle inte hjälpa när båda är hela.

**Återgång (DFS-004).** Om det valda överblockets träd är trasigt går monteringen tillbaka till
det senaste äldre överblocket i ringen vars träd är helt. Monteringsläget räknas om för målet
innan något ändras: okända `incompat`-funktioner i målet ger fel och ingen återgång, och läget
blir det striktaste av målets och det nyaste entydiga överblockets. Har nyare kod skrivit poolen
med funktioner som den här koden bara kan läsa, får en återgång alltså inte göra poolen
skrivbar: nästa bekräftelse skulle annars ersätta den kodens transaktioner. Lagning av trasiga
kopior vid läsning är en skrivning och görs bara när poolen får skrivas (DFS-006).

**Okända `incompat`-funktioner (DFS-004).** Ett överblock som är giltigt i allt utom att det
använder `incompat`-funktioner som koden inte känner till är skrivet av nyare kod. Det räknas som
sett (numret återanvänds aldrig) men används aldrig. Är det det nyaste entydiga överblocket
monteras poolen inte alls. Är det äldre monteras poolen bara för läsning: dess träd går inte att
följa, så det går inte att veta vilka block det använder, och en skrivning kunde förstöra dem.
Tidigare räknades ett sådant överblock som skadat, och monteringen kunde välja ett äldre och
sedan skriva en transaktion med samma nummer som den nyare koden.

## Trädnod

Ett B-träd med 17 byte stor nyckel (objekt, sort, position) och värden som ligger antingen
direkt i lövet (högst 1 024 byte) eller i egna datablock (högst 131 072 byte). Varje nod är ett
block (4 096 byte)
som en blockpekare med `type` 1 (trädnod), `level` = nodens nivå och **två kopior** pekar på.
Noden har ingen egen checksumma: pekarens `cksum` täcker hela blocket (Merkle-träd).

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 8 | `magic` | `"DFS-NODE"` |
| 8 | 1 | `level` | Samma som i pekaren. 0 = löv, högst 16 |
| 9 | 1 | `kind` | 0 = löv (bara när `level` = 0), 1 = inre nod (bara när `level` > 0) |
| 10 | 2 | `count` | Antal poster, minst 1 |
| 12 | 4 | reserverat | 0 |
| 16 | … | poster | Se nedan, tätt packade, nycklarna strikt stigande |
| … | … | resten | 0 |

**Nyckel** (17 byte): `obj` (8, LE), `kind` (1), `off` (8, LE). Nycklar jämförs fält för fält i
den ordningen, så allt som hör till ett objekt ligger intill varandra. Trädet tolkar inte
fälten; filer och kataloger definierar sina sorter ovanpå.

**Löv:** `key` (17), `vkind` (1), `len` (2), `value` (`len` byte).

| `vkind` | Betydelse | `len` |
|---|---|---|
| 0 | Värdet ligger här | högst 1 024 |
| 1 | Blockpekare till datablock (128 byte) | exakt 128 |
| övriga | Ogiltigt | |

**Pekare till datablock** (`vkind` 1): `type` 2 (data), `level` 0, `lsize` = `psize` mellan 1 och
131 072, ingen komprimering eller kryptering (finns inte än), och varje kopia på enhet 0 **helt
inom dataområdet**. Data har en kopia (`addr1` tom); en andra kopia är tillåten i formatet.
Värdet upptar `ceil(psize / 4096)` sammanhängande block; resten av sista blocket är nollor och
täcks inte av checksumman, som gäller `psize` byte. Ett löv med en pekare som bryter mot reglerna
räknas som en trasig nod, även om dess checksumma stämmer.

Datablock skrivs vid bekräftelsen, före lövet som pekar på dem, och ett värde som ändrats många
gånger i en transaktion skrivs en gång. Ett ersatt eller borttaget värdes block frigörs i den
transaktionen (med fördröjningen nedan). Vid montering kontrolleras pekarna och blocken räknas
som använda, men innehållet läses inte (det vore att läsa hela disken); det verifieras vid
läsning och vid skrubbning, som räknar ett datablock utan hel kopia som oläsbart.

**Inre nod:** `key` (17), blockpekare (128). Högst 28 poster. `key` är en undre gräns för nycklarna
i barnets delträd; en nyckel söks i det sista barnet vars `key` är mindre än eller lika med den.
Barnets pekare måste ha `type` 1 och `level` = nodens nivå − 1.

**Pekare till en trädnod (DFS-009)**, utöver blockpekarens allmänna regler: `type` 1, `lsize` =
`psize` = 4 096, ingen komprimering eller kryptering (finns inte än), `level` högst 16, och båda
kopiorna på enhet 0 **inom dataområdet**. En pekare som bryter mot det avvisas innan något läses
eller lagas, och noden räknas som trasig. Annars kunde en manipulerad rotpekare få läsningen att
räkna checksumma över fler byte än blocket har, eller få lagningen att skriva en trädnod över
etiketten eller överblocksringen.

En ändrad nod skrivs alltid till nya block (copy-on-write), en gång per transaktion. Den andra
kopian allokeras från en egen markör mitt i dataområdet, så att kopiorna hamnar långt isär.
Vid läsning används första kopian som stämmer med checksumman, och en trasig kopia lagas genom
att den hela skrivs tillbaka.

**Skrubbning (DFS-010).** Vanliga läsningar och monteringen läser bara tills en kopia stämmer,
så en trasig reservkopia märks inte där. Skrubbning läser båda kopiorna av varje nod i det senast
bekräftade trädet, rapporterar trasiga kopior och lagar dem när poolen får skrivas. Den körs när
systemet väljer, inte vid varje montering: den kostar två blockläsningar per nod.
En lagning räknas som gjord först när den är beständig (DFS-012): skrubbningen flushar enheten
innan den rapporterar, och misslyckas flushen ger den fel utan att något räknas som lagat.
Lagningar vid vanliga läsningar räknas på samma sätt först efter nästa flush (bekräftelse,
skrubbning eller montering).

**Montering med trasigt träd:** går trädet för det senaste överblocket inte att läsa helt
(någon nod trasig i båda kopiorna eller med ogiltig pekare), används det senaste äldre
överblocket vars träd är helt. Ett delträd som delas av flera transaktioner bedöms en gång, och
är det trasigt är det trasigt i alla träd som använder det (DFS-008). Att ett block redan setts
betyder inte att delträdet under det är helt. Bara noder som lästs och godkänts räknas som
använda block; en ogiltig eller oläsbar pekare gör det aldrig, inte heller när samma pekare finns
i flera överblock (DFS-011). Nästa
transaktion får ett nummer högre än alla som setts, så att det trasiga överblocket aldrig väljs
igen. Det är säkert tack vare fördröjningen nedan.

## Filer

Filsystemet ligger i trädet. Varje fil är ett **objekt** med ett 64-bitars nummer, och dess poster
har nycklar `(obj, sort, position)`:

| Nyckel | Värde | Lagring |
|---|---|---|
| `(0, 0, 0)` | Huvudpost (32 byte, nedan) | I lövet |
| `(obj, 1, 0)` | Inod (64 byte, nedan) | I lövet |
| `(obj, 2, pos)` | Filens stycke som börjar vid byte `pos` | I lövet om högst 1 024 byte, annars i datablock |
| `(dir, 3, hash)` | Katalogens poster vars namn har hashen `hash` (se "Kataloger") | I lövet |
| `(dir, 4, 0)` | Katalogens förälder | I lövet |

Objekt 0 är filsystemets eget, objekt 1 är rotkatalogen (skapas med filsystemet), och nya
objekt får nummer från 2 och uppåt. Ett nummer återanvänds aldrig.

**Huvudpost:**

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 8 | `magic` | `"DFS-FSYS"` |
| 8 | 2 | `version` | 1 |
| 10 | 1 | `name_policy` | 0 = namn jämförs byte för byte (se "Kataloger") |
| 11 | 5 | reserverat | 0 |
| 16 | 8 | `next_obj` | Nästa lediga objektnummer, minst 2 |
| 24 | 8 | reserverat | 0 |

**Inod:**

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 1 | `version` | 1 |
| 1 | 1 | `type` | 1 = fil, 2 = katalog |
| 2 | 1 | `chunk_log2` | Styckstorlek, 12–17 (4 KiB–128 KiB) |
| 3 | 1 | `flags` | 0 |
| 4 | 4 | `nlink` | Antal kataloglänkar |
| 8 | 8 | `size` | Storlek i byte, högst 2^62 |
| 16 | 8 | `mtime` | Senaste ändring av innehållet (ns) |
| 24 | 8 | `ctime` | Senaste ändring av inoden (ns) |
| 32 | 8 | `btime` | När objektet skapades (ns) |
| 40 | 24 | reserverat | 0 |

**Stycken:** filens innehåll delas i stycken om `2^chunk_log2` byte, och `pos` är styckets
första byte (en multipel av styckstorleken). Ett stycke lagras utan avslutande nollor och får
inte vara längre än styckstorleken. Ett stycke som saknas, och byte efter ett styckes lagrade
längd, läses som nollor (hål). Ett stycke som bara innehåller nollor lagras inte. Stycken efter
`size` finns inte: avkortning tar bort dem och kortar stycket som `size` hamnar mitt i.

Styckstorleken är en avvägning, som `recordsize` i ZFS. En skrivning ändrar hela stycken, så 4
KiB mitt i ett stycke om 128 KiB skriver om 128 KiB. Uppmätt med slumpade skrivningar om 4 KiB
i en fil på 16 MiB: 31x med 128 KiB-stycken och 4,8x med 4 KiB-stycken; sekventiell skrivning
med 128 KiB-stycken: 1,03x. Filer med små slumpade skrivningar (databaser, VM-avbilder) ska
därför få små stycken.

## Kataloger

En katalog är ett objekt med inodtyp 2. Dess `size` är 0, `chunk_log2` 17 och `nlink` 1 (en
katalog har exakt ett namn; `.` och `..` lagras inte). En fils `nlink` är antalet katalogposter
som pekar på den. Rotkatalogen (objekt 1) har `nlink` 1 utan att någon post pekar på den.

**Namn** (namnpolicy 0): 1–255 byte, inte `.` eller `..`, och varken `/` eller NUL. Namnet är
bytes, inte tolkad text: ingen teckenkodning, normalisering eller skiftlägesvikning, och två namn
är lika bara om alla byte är lika (som på Linux). En senare policy (t.ex. för skiftlägesokänsliga
kataloger) får ett nytt värde i huvudpostens `name_policy`; en läsare som inte känner igen värdet
monterar inte filsystemet.

**Poster:** namnets hash är de första 8 byte (LE) av SHA-384 över namnet. Alla namn i katalogen
`dir` med samma hash ligger i en **hink** under nyckeln `(dir, 3, hash)`. En hink är en följd av
poster, sorterade strikt stigande efter namn (bytevis, utan dubbletter), utan mellanrum:

| Storlek | Fält | Regel |
|---|---|---|
| 1 | `name_len` | 1–255 |
| `name_len` | `name` | Följer namnreglerna och har hinkens hash |
| 8 | `obj` | LE, minst 2 |
| 1 | `type` | 1 = fil, 2 = katalog; samma som objektets inod |

En hink är aldrig tom (den tas bort med sin sista post) och ryms i ett lövvärde (1 024 byte):
minst tre namn om 255 byte. Ett namn som inte ryms i sin hink avvisas (`BucketFull`); med 64
bitars hash kräver det flera namn med samma hash, vilket i praktiken bara händer om någon letar
fram kollisioner. Läsningen sker med nyckeln, så uppslag kostar ett trädsök oavsett katalogens
storlek, och listning går igenom nycklarna `(dir, 3, *)` i hashordning (inte namnordning).

**Förälder:** `(dir, 4, 0)` är föräldrakatalogens objektnummer (8 byte, LE). Roten är sin egen
förälder. `..` slås upp här, och en flytt av en katalog kontrollerar via föräldrakedjan att målet
inte ligger i katalogens eget delträd.

**Regler som läsaren kontrollerar:** en hink som bryter mot tabellen, en post vars typ inte
stämmer med inoden eller som pekar på ett objekt med `nlink` 0, och en saknad inod ger felet
`InvalidDirent` och ändrar ingenting. En föräldrakedja längre än 2^16 steg ger `InvalidInode`.

**Ändringar är allt eller inget:** varje katalogoperation (skapa, länka, ta bort, byta namn)
kontrollerar namn, typer, tomhet och hinkarnas storlek innan något ändras, och ändringen blir
beständig först med transaktionen (som allt annat). Att byta namn över ett befintligt namn
ersätter det, som `rename(2)`: fil över fil, eller katalog över tom katalog.

## Ledigt utrymme

Format v0 lagrar **ingen** karta över ledigt utrymme. Ett block i dataområdet är upptaget om det
går att nå från något giltigt överblock i ringarna för poolen, annars ledigt. Allokatorn byggs upp
så vid montering. Det kan aldrig bli inkonsekvent med träden, men kostar en genomgång av träden;
beständiga utrymmeskartor kan komma som funktionsflagga när pooler blir stora.

Regler som en skrivande implementation måste följa:

- Ett block som frigörs i transaktion `T` (den första vars träd inte pekar på det) får skrivas
  över eller kastas (TRIM) först när transaktion `T + 32` är bekräftad. Då finns inget överblock
  kvar i ringen som kan peka på det, så monteringen kan alltid falla tillbaka på en äldre
  transaktion om den senaste är skadad.
- Ett block som kastas med TRIM får inte allokeras förrän kastet är gjort.

## Funktionsflaggor

Tre bitmängder, som i ext4:

| Klass | Okänd bit betyder |
|---|---|
| `compat` | Ignoreras. Äldre kod kan läsa och skriva |
| `ro_compat` | Poolen får bara monteras för läsning |
| `incompat` | Poolen får inte monteras (`UnsupportedFeatures`) |

Format v0.2 definierar **inga** funktioner. Kryptering, komprimering och nya pekartyper läggs till
som bitar när de byggs.

## Blockpekare

128 byte. Säger var ett block ligger (en eller två kopior), hur stort det är och hur det
kontrolleras. Checksummorna i föräldrapekarna bildar ett Merkle-träd. 128 nollor är en **tom
pekare**.

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 16 | `addr0` | Första kopian (se adress nedan). Aldrig tom |
| 16 | 16 | `addr1` | Andra kopian, eller tom. **Krävs för metadata** (`type` 1). Får inte överlappa `addr0` på samma enhet (se nedan) |
| 32 | 4 | `lsize` | Logisk storlek i byte, 1 till 1 MiB |
| 36 | 4 | `psize` | Lagrad storlek i byte, 1 till `lsize`. Utan komprimering = `lsize` |
| 40 | 8 | `birth_txg` | Transaktionen där blocket skrevs, ≥ 1 |
| 48 | 4 | `key_gen` | Volymnyckelns generation. 0 när okrypterat |
| 52 | 1 | `enc_alg` | 0 = ingen. Reserverat: 1 AES-256-GCM-SIV, 2 AES-256-GCM, 3 XChaCha20-Poly1305 |
| 53 | 1 | `comp_alg` | 0 = ingen. Reserverat: 1 LZ4, 2 zstd |
| 54 | 1 | `cksum_alg` | 1 = SHA-384, första 128 bitarna. 0 är otillåtet |
| 55 | 1 | `type` | 1 = trädnod (metadata), 2 = fildata |
| 56 | 1 | `level` | Nivå i trädet, 0 = löv. Fildata har alltid 0 |
| 57 | 1 | `flags` | Inga definierade, 0 |
| 58 | 2 | reserverat | 0 |
| 60 | 12 | `nonce` | 96-bitars räknare inom transaktionen. 0 när okrypterat |
| 72 | 24 | `salt` | Transaktionens 192-bitars salt. 0 när okrypterat |
| 96 | 16 | `cksum` | Checksumma över blockets lagrade byte (`psize` byte), alltid |
| 112 | 16 | `tag` | AEAD-tagg. 0 när okrypterat |

**Adress** (16 byte):

| Position | Storlek | Fält | Regel |
|---|---|---|---|
| 0 | 4 | `device` | Enhetens index i poolen |
| 4 | 4 | reserverat | 0 |
| 8 | 8 | `block` | Blocknummer. 0 = tom adress (block 0 är alltid etiketten), och då måste `device` också vara 0 |

Adressen tolkas via poolens **indirektionstabell** (DFS.md: krympning och flytt). I v0 är tabellen
tom och adressen är den fysiska platsen. En kopia upptar `ceil(psize / 4096)` block. Byte efter
`psize` i sista blocket skrivs som noll och ingår inte i checksumman.

**Kopiornas intervall (DFS-001, fryst regel).** Varje kopia upptar intervallet
`[block, block + ceil(psize / 4096))`. Slutet räknas med kontrollerad aritmetik: om
`block + ceil(psize / 4096)` inte ryms i u64 är pekaren ogiltig. Ligger `addr0` och `addr1` på
samma `device` får intervallen inte överlappa, inte ens med ett block (100–103 och 102–105 är
ogiltigt, 100–103 och 104–107 är giltigt). På olika enheter är samma blocknummer tillåtet. En
läsare som ser överlappande kopior avvisar pekaren i stället för att läsa den, eftersom två
"kopior" som delar block inte ger någon redundans.

**`cksum` och `tag` är skilda fält.** Checksumman räknas över de lagrade (eventuellt krypterade)
byten, så skrubbning och lagning från den andra kopian fungerar utan nycklar. Taggen autentiserar
innehållet när krypteringen finns. Okrypterat är taggen noll och checksumman det enda skyddet.

**Saltet ligger i varje pekare** (24 byte), inte i en salttabell per transaktion. Det besvarar den
öppna frågan i DFS.md: enklast och robustast, ingen extra struktur som kan gå förlorad, och pekaren
ryms ändå i 128 byte.

## Bygga för kärnan (`no_std`)

`dfs` bygger utan `std` (`--no-default-features`). Kärnans mål `x86_64-unknown-none` saknar
flyttalsregister (soft-float), och `sha2` väljer annars SIMD-varianter som inte går att kompilera
där. Lägg då till `--cfg sha2_backend="soft"` i `RUSTFLAGS`, som CI gör. DFS ska enligt
mikrokärnans design köra i användarläge, där SIMD finns, så det gäller bara kontrollbygget.

## Ändringar

| Version | Ändring |
|---|---|
| 0.1 | Första utkastet: etikett, överblock, blockpekare |
| 0.2 | Trädnoder: nyckel 17 byte (objekt, sort, position) i stället för `u64`; löv får `vkind` och värden i datablock (steg 7a) |
| 0.3 | Filer: huvudpost, inod och stycken ovanpå trädet (steg 7b) |
| 0.4 | Kataloger: hinkar `(dir, 3, hash)`, förälder `(dir, 4, 0)`, `name_policy` i huvudposten, rotkatalogen skapas med filsystemet (steg 7c) |

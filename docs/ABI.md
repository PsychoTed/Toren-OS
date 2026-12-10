# ABI: gränssnittet mellan kärna och användarläge

Status: utkast. Första versionen (ABI v0) byggs i v0.4. Det finns inget stabilitetslöfte före 1.0,
men varje ändring är medveten, versionerad och står i CHANGELOG.md.

## Principer

1. **Språkneutralt.** Ett program i C, Zig, Go eller assembler ska kunna anropa kärnan utan att känna
   till Rust. **Rusts interna ABI och typer (`&str`, `Option`, enum med data, `Vec`) används aldrig i
   gränssnittet.** Allt är heltal med fast storlek, pekare + längd, och strukturer med uttrycklig
   layout (little-endian, uttrycklig utfyllnad, som `#[repr(C)]` med fasta fält).
2. **Handtag, inte sökvägar.** Systemanrop tar capability-handtag (`u32`, index i processens tabell).
3. **Versionerat.** `abi_version()` returnerar (major, minor). Ett systemanrops nummer får aldrig byta
   betydelse. Ändrat beteende = nytt nummer, det gamla finns kvar eller tas bort i en ny major.
4. **Felkoder, inte text.** Kärnan returnerar numeriska felkoder och strukturerade händelser.
   Översättning till språk sker i användarläge (DESIGN.md, i18n).
5. **Få systemanrop.** Det mesta går via IPC till tjänster. Kärnan har bara det som rör minne,
   trådar, capabilities, IPC, avbrott och tid.

## Anropskonvention

| | x86_64 | aarch64 |
|---|---|---|
| Instruktion | `syscall` | `svc #0` |
| Anropsnummer | `rax` | `x8` |
| Argument 1–6 | `rdi, rsi, rdx, r10, r8, r9` | `x0`–`x5` |
| Status (0 = ok, annars felkod) | `rax` | `x0` |
| Returvärde | `rdx` | `x1` |

Status och värde returneras separat, så att ett giltigt värde aldrig kan förväxlas med ett fel.
Strängar är UTF-8 som (pekare, längd), aldrig nollterminerade.

Ett okänt anropsnummer ger `NOT_SUPPORTED`. På x86_64 skriver processorn över `rcx` och `r11`
(`syscall`); alla andra register än `rax` och `rdx` är oförändrade efter anropet. Flaggorna IOPL, NT,
RF och VM kan aldrig sättas av ett program.

### Start och fel (x86_64, sedan 0.4)

- Programmet startar i 64-bitarsläge på sin ingång med `rsp` = stackens topp (`0x7FFF_FFF0_0000`,
  16 KiB), alla andra register 0 och avbrott på. Startblocket (nedan) kommer senare.
- Flyttal och SIMD (x87, SSE, AVX) finns inte än: de ger #NM eller #UD och avslutar processen.
- Ett undantag i programmet avslutar processen och ger händelsen `USER_FAULT`. Ett systemanrop vars
  returadress inte ligger i användarhalvan avslutar också processen.

## Felkoder (stabila nummer)

| Kod | Namn | Betydelse |
|---|---|---|
| 0 | `OK` | |
| 1 | `INVALID_HANDLE` | Handtaget finns inte i processens tabell |
| 2 | `CAP_DENIED` | Handtaget saknar rättigheten |
| 3 | `CAP_REVOKED` | Capabilityn har återkallats |
| 4 | `NO_MEMORY` | Minnesbudgeten räcker inte |
| 5 | `INVALID_ARGUMENT` | Felaktigt argument (adress, längd, flagga) |
| 6 | `WOULD_BLOCK` | Skulle blockera och anropet var icke-blockerande |
| 7 | `TIMED_OUT` | Tidsgränsen gick ut |
| 8 | `PEER_DEAD` | Andra sidan i IPC finns inte längre |
| 9 | `NOT_SUPPORTED` | Finns inte i den här ABI-versionen eller på den här hårdvaran |
| 10 | `WX_VIOLATION` | Begärd mappning skulle bryta W^X |

Nya koder läggs till i slutet. Nummer återanvänds aldrig.

## Strukturerade händelser från kärnan

Kärnan skriver händelser, inte meningar. Format:

```
u32 event_id     t.ex. MEMORY_ALLOCATION_FAILED
u16 severity     debug, info, warning, error, fatal
u16 field_count
u64 timestamp_ns sedan start
u32 pid          0 = kärnan själv
fält: (u16 nyckel-id, u8 typ, värde) × field_count
```

Exempel: `MEMORY_ALLOCATION_FAILED requested=4096 available=1024 pid=1042`. Skalet eller en loggtjänst
översätter till "Minnesallokeringen misslyckades." på användarens språk. Händelse-ID:n är stabila och
översätts aldrig. Panikskärmen och tidig boot är undantag: där skriver kärnan själv en minimal text,
eftersom inga tjänster finns.

### Händelse-ID:n (stabila nummer, sedan 0.3)

Definieras i `kernel/src/event.rs`. Samma regler som felkoderna: nya läggs till i slutet, nummer och
namn ändras aldrig och återanvänds aldrig.

| ID | Namn | Allvar | Fält |
|---|---|---|---|
| 1 | `BOOT_COMPLETE` | info | `version`, `mem_free_kib` |
| 2 | `CPU_EXCEPTION` | fatal | `vector`, `rip`, vid sidfel även `address`, `reason` |
| 3 | `KERNEL_PANIC` | fatal | `file`, `line` |
| 4 | `MEMORY_ALLOCATION_FAILED` | error | `requested`, `available` (byte) |
| 5 | `SELFTEST_FINISHED` | info/error | `passed`, `total` |
| 6 | `WX_AUDIT_FAILED` | error | `violations` |
| 7 | `SETTING_CHANGED` | info | `setting`, `value` |
| 8 | `MEMORY_RECLAIMED` | info, warning (med 0) om en kärna inte hann lämna bootladdarens minne eller parkerades | `reclaimed_kib` |
| 9 | `SMP_STARTED` | info, warning om färre kärnor startade än som fanns | `cpus`, `expected` |
| 10 | `USER_FAULT` | warning | `pid`, `vector`, `rip`, vid sidfel även `address`, `reason` (sedan 0.4) |

Fältnycklar (`u16`): 1 `version`, 2 `mem_free_kib`, 3 `boot_ms` (reserverad), 4 `vector`, 5 `rip`,
6 `address`, 7 `reason`, 8 `requested`, 9 `available`, 10 `passed`, 11 `total`, 12 `violations`,
13 `setting`, 14 `value`, 15 `file`, 16 `line`, 17 `reclaimed_kib`, 18 `cpus`, 19 `expected`,
20 `pid`.

`reason` för sidfel: `stack_guard`, `heap_guard`, `null`, `not_mapped`, `exec_nx`, `write_readonly`,
`user_access` (kärnan läste eller skrev användarminne, SMAP), `user_exec` (kärnan körde
användarminne, SMEP), `other`.

I 0.3 finns händelserna bara inne i kärnan: en ringbuffert med de senaste 32, som skalet visar med
`log` (översatt beskrivning + oöversatta fält) och `log --json`. Den binära formen ovan används när
händelser går över gränsen till användarläge (0.4 och 0.5). JSON-formen:

```json
{"id":2,"event":"CPU_EXCEPTION","severity":"fatal","time_ms":20,"pid":0,
 "fields":{"vector":14,"rip":"0xffffffff8000a1b2","address":"0x10","reason":"null"}}
```

Adresser är strängar i hex, eftersom JSON-tal över 2^53 tappar precision i många språk.

## Systemanrop i ABI v0 (v0.4)

Status: 0–8 finns sedan 0.4 steg 3 (ABI 0.1). Felaktiga pekare och argument ger alltid en felkod,
aldrig ett fel i kärnan.

| Nr | Namn | Argument → värde |
|---|---|---|
| 0 | `abi_version` | → `(major << 32) \| minor`, i dag 0.1 |
| 1 | `exit` | `code` (32 bitar). Avslutar processen och alla dess trådar. Returnerar aldrig |
| 2 | `yield` | Lämna CPU:n |
| 3 | `debug_write` | `ptr`, `len` (högst 4096, UTF-8) → antal byte. `NO_MEMORY` om kärnan inte kan allokera bufferten. Tillfälligt: tas bort när konsolen blir en tjänst |
| 4 | `mem_map` | `addr`, `len` (sidjusterade, högst 16 MiB), `flags` (bit 0 skrivbart, bit 1 körbart) → antal sidor. Nollställt minne. Skrivbart + körbart ger `WX_VIOLATION`; bara körbart ger `NOT_SUPPORTED` i 0.4. Allt eller inget. Högst 64 MiB per process (`NO_MEMORY`). `NO_MEMORY` också vid minnesbrist, även när en sidtabell inte kan skapas (DOS-034). Kvoten, mappningen och en eventuell återställning sker som en enhet per adressrymd: samtidiga anrop går aldrig tillsammans över gränsen, och ett misslyckat anrop tar bara bort sina egna sidor (DOS-031) |
| 5 | `mem_unmap` | `addr`, `len` (sidjusterade) → antal borttagna sidor |
| 6 | `thread_create` | `entry`, `stack` (16-justerad), `arg` (blir `rdi`) → tråd-id. Högst 16 trådar per process; `NO_MEMORY` också när kärnan saknar minne för tråden |
| 7 | `clock_get` | → monoton tid i nanosekunder sedan start (TSC) |
| 8 | `thread_exit` | Avslutar den anropande tråden; var den den sista slutar processen med kod 0 |

v0.5 lägger till `cap_derive`, `cap_revoke`, `cap_close`, `cap_info`, `ipc_call`, `ipc_recv`,
`ipc_reply`, `notify_signal`, `notify_wait`.

## Processstart

En ny process får ett startblock (på en känd adress, beskriven av ett register vid start) med:
ABI-version, argument (UTF-8), och en tabell över de capabilities föräldern gett den (namn → handtag).
Ingen global miljö, inga ärvda rättigheter utöver dem.

## Förberett för personligheter (ADR-0017)

Krav som ABI:t ska uppfylla från början, så att Linux-personligheten och egna program kan byggas utan
att kärnan görs om. Beteendet och säkerhetskontraktet är låsta, inte implementationen. Detaljer och
tidpunkter i [ADR-0017](adr/0017-personligheter-och-abi-forberedelser.md):

1. **Personlighet per process**, bestämd när processen skapas (0 = eget ABI, 1 reserverad för Linux).
   Den ändrar aldrig processens capabilities.
2. **Uppanrop** till en hanterare i processen vid fel och reflekterade anrop, med säkerhetskontrakt:
   validerad kontext vid återgång (aldrig högre privilegier), egen uppanropsstack, tak för nästling,
   avbrutna anrop med uttrycklig status, begränsad kö per tråd. Utan hanterare avslutas processen som
   i dag.
3. **Vänteprimitiv på användaradress** med vänta-på-flera, nycklar i delat minne och absolut tidsgräns.
4. **Tidssida** (skrivskyddad, TSC-parametrar under sekvensräknare, adress i startblocket).
   `clock_get` finns kvar som reserv.
5. **Minnesobjekt** som kan delas och klonas med kopiering-vid-skrivning.
6. **Trådtillstånd:** FS/GS-bas per tråd via systemanrop (FSGSBASE avstängt tills DOS-029 är löst),
   XSAVE-område av rätt storlek, reserverad GDT-plats för 32-bitars användarkod.
7. **Ett väntanrop** för notifieringar, köer och vänteord.

Snabbvägar i kärnan för Linux-anrop läggs bara till efter mätningar med prestandasviten (ADR-0017,
krav 9).

## Öppna frågor

- Ska program anropa kärnan direkt eller alltid via ett litet bibliotek (`libdisruption`)? Förslag:
  ABI:t är kontraktet, biblioteket är bekvämlighet.
- Fältnycklarnas registry ligger i dag i `event.rs`. När översättningen flyttar till användarläge
  (0.5) behövs en fil som både kärna och översättning läser.
- Hur visas ABI-versionen för Linux-lagret, som har sitt eget ABI (se COMPATIBILITY.md)? Personligheten
  (ADR-0017) har sin egen tabell, så `abi_version` gäller bara det egna ABI:t.

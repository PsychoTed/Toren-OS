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

## Systemanrop i ABI v0 (v0.4, förslag)

| Nr | Namn | Syfte |
|---|---|---|
| 0 | `abi_version` | Major/minor |
| 1 | `exit` | Avsluta processen |
| 2 | `yield` | Lämna CPU:n |
| 3 | `debug_write` | Tillfälligt: skriv till konsolen. Tas bort när konsolen blir en tjänst |
| 4 | `mem_map` | Mappa minne från en minnes-capability (W^X kontrolleras) |
| 5 | `mem_unmap` | |
| 6 | `thread_create` | |
| 7 | `clock_get` | Monoton tid |

v0.5 lägger till `cap_derive`, `cap_revoke`, `cap_close`, `cap_info`, `ipc_call`, `ipc_recv`,
`ipc_reply`, `notify_signal`, `notify_wait`.

## Processstart

En ny process får ett startblock (på en känd adress, beskriven av ett register vid start) med:
ABI-version, argument (UTF-8), och en tabell över de capabilities föräldern gett den (namn → handtag).
Ingen global miljö, inga ärvda rättigheter utöver dem.

## Öppna frågor

- Ska program anropa kärnan direkt eller alltid via ett litet bibliotek (`libdisruption`)? Förslag:
  ABI:t är kontraktet, biblioteket är bekvämlighet.
- Format för fältnycklarna i händelser (registry i en fil som både kärna och översättning läser).
- Hur visas ABI-versionen för Linux-lagret, som har sitt eget ABI (se COMPATIBILITY.md)?
